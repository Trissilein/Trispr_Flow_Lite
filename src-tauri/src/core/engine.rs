//! `whisper-server` as a child process.
//!
//! Started lazily (first key press warms it), on its own port, tied to the
//! app by a Job Object, stopped after `engine_idle_timeout_s` so VRAM returns
//! to 0. The idle watcher thread exists only while the server runs.
//!
//! The lock is never held while the server starts or answers: `stop` always
//! returns at once. A generation counter tells a start that it was cancelled.

use crate::core::audio::TARGET_RATE;
use crate::core::events::{Event, EventBus};
use crate::core::pipeline::TextStages;
use crate::core::platform;
use crate::core::settings::Settings;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Preferred port. The old app uses 8178; both run side by side.
pub const PREFERRED_PORT: u16 = 8231;
const START_TIMEOUT: Duration = Duration::from_secs(90);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// Paths of this development machine, only with the `dev-paths` feature.
/// The feature is in `default` for now (the engine pack is not published
/// yet); take it out of `default` before the first external release. The
/// release bundle (`npm run bundle`) is built without it.
#[cfg(feature = "dev-paths")]
const DEV_ENGINE_DIR: Option<&str> = Some(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../spikes/rt195/vulkan"
));
#[cfg(feature = "dev-paths")]
const DEV_MODEL: Option<&str> = Some(r"D:\GIT\whisper.cpp\models\ggml-large-v3-turbo.bin");
#[cfg(not(feature = "dev-paths"))]
const DEV_ENGINE_DIR: Option<&str> = None;
#[cfg(not(feature = "dev-paths"))]
const DEV_MODEL: Option<&str> = None;

/// Keys a module can answer through `TextStages::resolve_path`.
pub const KEY_ENGINE_DIR: &str = "engine_dir";
pub const KEY_MODEL_PATH: &str = "model_path";

#[derive(Clone, Debug, PartialEq)]
pub struct EnginePaths {
    pub exe: PathBuf,
    pub model: PathBuf,
}

fn non_empty(v: Option<String>) -> Option<PathBuf> {
    v.filter(|v| !v.trim().is_empty()).map(PathBuf::from)
}

/// First candidate that exists; if none does, the first one there is (so the
/// message names the path the user set); an empty path when there is none.
fn pick(
    candidates: impl IntoIterator<Item = Option<PathBuf>>,
    exists: impl Fn(&PathBuf) -> bool,
) -> PathBuf {
    let all: Vec<PathBuf> = candidates.into_iter().flatten().collect();
    all.iter()
        .find(|p| exists(p))
        .or_else(|| all.first())
        .cloned()
        .unwrap_or_default()
}

/// Env (`TFL_ENGINE_DIR`, `TFL_MODEL`), then settings (the user's own
/// choice), then what a module provides (`hooks`: the updater's installed
/// components), then the development default. The first that exists wins.
pub fn resolve_paths_with(s: &Settings, hooks: Option<&Arc<dyn TextStages>>) -> EnginePaths {
    let hook = |key: &str| hooks.and_then(|h| h.resolve_path(key));
    let dir = pick(
        [
            non_empty(std::env::var("TFL_ENGINE_DIR").ok()),
            non_empty(s.engine_dir.clone()),
            hook(KEY_ENGINE_DIR),
            DEV_ENGINE_DIR.map(PathBuf::from),
        ],
        |d| d.join("whisper-server.exe").is_file(),
    );
    let model = pick(
        [
            non_empty(std::env::var("TFL_MODEL").ok()),
            non_empty(s.model_path.clone()),
            hook(KEY_MODEL_PATH),
            DEV_MODEL.map(PathBuf::from),
        ],
        |m| m.is_file(),
    );
    EnginePaths {
        exe: if dir.as_os_str().is_empty() {
            PathBuf::new()
        } else {
            dir.join("whisper-server.exe")
        },
        model,
    }
}

/// Without module answers: env, settings, development default.
#[allow(dead_code)] // used by the updater module and tests
pub fn resolve_paths(s: &Settings) -> EnginePaths {
    resolve_paths_with(s, None)
}

/// One clear sentence when something is missing.
pub fn check_paths(p: &EnginePaths) -> Result<(), String> {
    if p.exe.as_os_str().is_empty() || p.model.as_os_str().is_empty() {
        return Err(
            "Setup needed: the speech engine and model are not installed. Open settings to download them."
                .into(),
        );
    }
    if !p.exe.is_file() {
        return Err(format!(
            "Speech engine not found at {}. Set engine_dir in settings or TFL_ENGINE_DIR.",
            p.exe.display()
        ));
    }
    if !p.model.is_file() {
        return Err(format!(
            "Speech model not found at {}. Set model_path in settings or TFL_MODEL.",
            p.model.display()
        ));
    }
    Ok(())
}

/// Result of one request.
#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    pub text: String,
    /// The language code set in settings, or `None` for "auto" (the json
    /// answer does not name the detected language).
    pub language: Option<String>,
    /// Duration of the `/inference` request, without an engine start.
    pub ms: u64,
    /// File name of the model that answered.
    pub model: Option<String>,
}

/// What `engine_info` reports about the speech engine.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct EngineInfo {
    /// whisper.cpp version; "unknown" when nothing names it (the packs carry
    /// no version resource and whisper-server has no `--version`).
    pub version: String,
    /// `vulkan`, `cuda`, `cpu` from the libraries next to the exe, else "unknown".
    pub backend: &'static str,
    pub engine_dir: Option<String>,
    pub model: Option<String>,
    pub running: bool,
    pub port: Option<u16>,
}

/// Backend from the ggml libraries in the engine folder.
pub fn backend_of(dir: &Path) -> &'static str {
    let has = |f: &str| dir.join(f).is_file();
    if has("ggml-cuda.dll") {
        "cuda"
    } else if has("ggml-vulkan.dll") {
        "vulkan"
    } else if has("ggml-cpu.dll") || has("whisper.dll") {
        "cpu"
    } else {
        "unknown"
    }
}

fn file_name(p: &Path) -> Option<String> {
    p.file_name().map(|n| n.to_string_lossy().into_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Stopped,
    Starting,
    Running,
}

struct Inner {
    phase: Phase,
    child: Option<Child>,
    paths: Option<EnginePaths>,
    port: u16,
    last_used: Instant,
    /// Dictation requests in progress or waiting for the engine.
    busy: usize,
    /// One background request (live transcript) in flight.
    background: bool,
    /// Bumped by every start and stop; a start that sees a newer one gives up.
    generation: u64,
}

/// Builds the server command; replaced in tests.
type Launcher = fn(&EnginePaths, u16) -> Command;
/// True when `port` answers as our server; replaced in tests.
type Probe = fn(u16) -> bool;

pub struct Engine {
    inner: Mutex<Inner>,
    wake: Condvar,
    bus: Arc<EventBus>,
    log_dir: PathBuf,
    launcher: Launcher,
    probe: Probe,
}

fn whisper_command(paths: &EnginePaths, port: u16) -> Command {
    let mut cmd = Command::new(&paths.exe);
    cmd.arg("-m")
        .arg(&paths.model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .current_dir(paths.exe.parent().unwrap_or(Path::new(".")));
    cmd
}

impl Engine {
    pub fn new(bus: Arc<EventBus>, log_dir: PathBuf) -> Arc<Self> {
        Self::with(bus, log_dir, whisper_command, is_whisper_server)
    }

    fn with(bus: Arc<EventBus>, log_dir: PathBuf, launcher: Launcher, probe: Probe) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                phase: Phase::Stopped,
                child: None,
                paths: None,
                port: 0,
                last_used: Instant::now(),
                busy: 0,
                background: false,
                generation: 0,
            }),
            wake: Condvar::new(),
            bus,
            log_dir,
            launcher,
            probe,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Paths with the answers of enabled modules (installed components).
    pub fn paths(&self, settings: &Settings) -> EnginePaths {
        resolve_paths_with(settings, self.bus.stages())
    }

    pub fn is_running(&self) -> bool {
        self.lock().phase == Phase::Running
    }

    /// Version, backend, paths, running state and port, read on demand.
    pub fn info(&self, settings: &Settings) -> EngineInfo {
        let (running, port) = {
            let g = self.lock();
            (g.phase == Phase::Running, g.port)
        };
        let paths = self.paths(settings);
        let dir = paths.exe.parent().filter(|d| !d.as_os_str().is_empty());
        EngineInfo {
            version: "unknown".into(),
            backend: dir.map(backend_of).unwrap_or("unknown"),
            engine_dir: dir.map(|d| d.display().to_string()),
            model: file_name(&paths.model),
            running,
            port: running.then_some(port),
        }
    }

    /// No request in flight (or not running). For the updater: swap only then.
    #[allow(dead_code)] // module API, used from wave 3 on
    pub fn is_idle(&self) -> bool {
        let g = self.lock();
        g.phase != Phase::Running || (g.busy == 0 && !g.background)
    }

    /// Start in the background so model loading overlaps with speaking.
    pub fn warm_async(self: &Arc<Self>, settings: Settings) {
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("engine-warm".into())
            .spawn(move || {
                if let Err(e) = me.ensure_running(&settings) {
                    log::warn!("engine: warm-up failed: {e}");
                }
            });
        if let Err(e) = spawned {
            // Not fatal: the transcription starts the engine itself.
            log::warn!("engine: cannot spawn warm-up thread: {e}");
        }
    }

    /// Returns the port of a running, healthy server. Blocks while it starts,
    /// without holding the lock.
    pub fn ensure_running(self: &Arc<Self>, settings: &Settings) -> Result<u16, String> {
        let paths = self.paths(settings);
        let mut g = self.lock();
        loop {
            match g.phase {
                Phase::Starting => {
                    g = self.wake.wait(g).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                Phase::Running => {
                    let alive = g
                        .child
                        .as_mut()
                        .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
                    if alive && g.paths.as_ref() == Some(&paths) {
                        g.last_used = Instant::now();
                        return Ok(g.port);
                    }
                    log::info!("engine: restarting (exited or paths changed)");
                    Self::kill(&mut g);
                }
                Phase::Stopped => {}
            }
            break;
        }
        check_paths(&paths)?;
        let port = free_port();
        let log_path = self.log_dir.join("whisper-server.log");
        let _ = std::fs::create_dir_all(&self.log_dir);
        let log_file = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
        let mut cmd = (self.launcher)(&paths, port);
        cmd.stdin(Stdio::null())
            .stdout(log_file.try_clone().map_err(|e| e.to_string())?)
            .stderr(log_file);
        platform::hide_console(&mut cmd);
        let started = Instant::now();
        let child = cmd
            .spawn()
            .map_err(|e| format!("Speech engine could not start: {e}"))?;
        platform::assign_to_job(&child);
        log::info!("engine: started pid {} on port {port}", child.id());
        g.generation += 1;
        let generation = g.generation;
        g.child = Some(child);
        g.paths = Some(paths);
        g.port = port;
        g.phase = Phase::Starting;
        drop(g);

        let ready = self.wait_ready(generation, port, &log_path, started);

        let mut g = self.lock();
        if g.generation != generation {
            return Err("Speech engine was stopped while it started.".into());
        }
        match ready {
            Ok(()) => {
                g.phase = Phase::Running;
                g.last_used = Instant::now();
                drop(g);
                self.wake.notify_all();
                log::info!("engine: ready after {} ms", started.elapsed().as_millis());
                self.bus.publish(Event::Engine { running: true });
                self.spawn_idle_watch(generation, settings.engine_idle_timeout_s);
                Ok(port)
            }
            Err(e) => {
                Self::kill(&mut g);
                drop(g);
                self.wake.notify_all();
                Err(e)
            }
        }
    }

    /// Health poll and warm-up, outside the lock.
    fn wait_ready(
        &self,
        generation: u64,
        port: u16,
        log_path: &Path,
        started: Instant,
    ) -> Result<(), String> {
        let stopped = || Err("Speech engine was stopped while it started.".to_string());
        loop {
            {
                let mut g = self.lock();
                if g.generation != generation {
                    return stopped();
                }
                match g.child.as_mut().map(Child::try_wait) {
                    Some(Ok(None)) => {}
                    Some(Ok(Some(status))) => {
                        return Err(format!(
                            "Speech engine stopped during start ({status}). Last log lines: {}",
                            log_tail(log_path)
                        ))
                    }
                    _ => return stopped(),
                }
            }
            // The server binds its port only after the model is loaded.
            if (self.probe)(port) {
                break;
            }
            if started.elapsed() > START_TIMEOUT {
                return Err("Speech engine did not answer within 90 s.".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        log::info!(
            "engine: listening after {} ms",
            started.elapsed().as_millis()
        );
        // The first inference compiles GPU kernels (2.8 s with a cold driver
        // shader cache). Pay it here, while the user is still speaking. A stop
        // kills the child, so this request then fails fast.
        let silence = vec![0.0f32; TARGET_RATE as usize];
        if let Err(e) = request(port, &encode_wav(&silence), "en", None) {
            log::warn!("engine: warm-up request failed: {e}");
        }
        Ok(())
    }

    /// Wakes only at the idle deadline; ends with the server.
    fn spawn_idle_watch(self: &Arc<Self>, generation: u64, timeout_s: u32) {
        let me = self.clone();
        let timeout = Duration::from_secs(timeout_s as u64);
        let spawned = std::thread::Builder::new()
            .name("engine-idle".into())
            .spawn(move || {
                let mut g = me.lock();
                loop {
                    if g.generation != generation || g.phase != Phase::Running {
                        return;
                    }
                    let idle = g.last_used.elapsed();
                    if g.busy == 0 && !g.background && idle >= timeout {
                        log::info!("engine: idle for {} s, stopping", idle.as_secs());
                        Self::kill(&mut g);
                        drop(g);
                        me.bus.publish(Event::Engine { running: false });
                        return;
                    }
                    let wait = timeout.saturating_sub(idle).max(Duration::from_secs(1));
                    g = me
                        .wake
                        .wait_timeout(g, wait)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            });
        if let Err(e) = spawned {
            log::warn!("engine: no idle watcher ({e}); the engine stays loaded until exit");
        }
    }

    fn kill(g: &mut Inner) {
        if let Some(mut child) = g.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        g.paths = None;
        g.phase = Phase::Stopped;
    }

    /// Stops a running or starting server. Never waits for a start to finish.
    pub fn stop(&self) {
        let was = {
            let mut g = self.lock();
            let was = g.phase != Phase::Stopped;
            Self::kill(&mut g);
            g.generation += 1;
            was
        };
        self.wake.notify_all();
        if was {
            self.bus.publish(Event::Engine { running: false });
        }
    }

    /// Dictation request: starts the engine when needed and has priority.
    pub fn transcribe(
        self: &Arc<Self>,
        settings: &Settings,
        samples: &[f32],
        prompt: Option<&str>,
    ) -> Result<Transcript, String> {
        self.lock().busy += 1;
        let result = self.ensure_running(settings).and_then(|port| {
            let t = Instant::now();
            let mut r = request(port, &encode_wav(samples), &settings.language, prompt)?;
            r.ms = t.elapsed().as_millis() as u64;
            Ok(r)
        });
        let mut g = self.lock();
        g.busy -= 1;
        g.last_used = Instant::now();
        let model = g.paths.as_ref().and_then(|p| file_name(&p.model));
        result.map(|t| Transcript { model, ..t })
    }

    /// For modules (live transcript). Never starts the engine, never queues:
    /// `Err("busy")` while a dictation request waits or runs, or while another
    /// background request is in flight. A dictation that arrives during a
    /// background request waits for at most that one request.
    #[allow(dead_code)] // module API, used from wave 3 on
    pub fn transcribe_background(
        &self,
        settings: &Settings,
        samples: &[f32],
        prompt: Option<&str>,
    ) -> Result<Transcript, String> {
        let port = {
            let mut g = self.lock();
            if g.phase != Phase::Running {
                return Err("engine not running".into());
            }
            if g.busy > 0 || g.background {
                return Err("busy".into());
            }
            g.background = true;
            g.port
        };
        let result = request(port, &encode_wav(samples), &settings.language, prompt);
        let mut g = self.lock();
        g.background = false;
        g.last_used = Instant::now();
        result
    }
}

fn free_port() -> u16 {
    if TcpListener::bind(("127.0.0.1", PREFERRED_PORT)).is_ok() {
        return PREFERRED_PORT;
    }
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(PREFERRED_PORT)
}

/// The port answers with whisper-server's own page. A program that took the
/// port in the meantime answers differently, and our child then exits on the
/// failed bind (checked in `wait_ready`).
fn is_whisper_server(port: u16) -> bool {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(500))
        .build()
        .get(&format!("http://127.0.0.1:{port}/"))
        .call()
        .ok()
        .and_then(|r| r.into_string().ok())
        .is_some_and(|body| body.to_lowercase().contains("whisper.cpp server"))
}

fn log_tail(path: &Path) -> String {
    let mut s = String::new();
    if let Ok(mut f) = std::fs::File::open(path) {
        let _ = f.read_to_string(&mut s);
    }
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" | ")
}

/// 16-bit PCM mono WAV in memory.
pub fn encode_wav(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + samples.len() * 2);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&TARGET_RATE.to_le_bytes());
    w.extend_from_slice(&(TARGET_RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    w
}

/// Multipart body for `POST /inference`. `prompt` biases the decoder (vocabulary).
fn inference_body(wav: &[u8], language: &str, prompt: Option<&str>, boundary: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav.len() + 1024);
    let _ = write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(b"\r\n");
    let prompt = prompt.map(str::trim).filter(|p| !p.is_empty());
    // Deterministic, no timestamps, no fallback loops: lowest latency for short
    // takes. Not verbose_json: it would name the detected language but costs
    // 35 to 45 ms more per request (measured with jfk.wav, 2026-11-21).
    let fields = [
        ("response_format", "json"),
        ("language", language),
        ("no_timestamps", "true"),
        ("temperature", "0.0"),
        ("temperature_inc", "0.0"),
        ("best_of", "1"),
        ("suppress_nst", "true"),
    ];
    for (name, value) in fields.into_iter().chain(prompt.map(|p| ("prompt", p))) {
        let _ = write!(
            body,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    let _ = write!(body, "--{boundary}--\r\n");
    body
}

fn parse_answer(value: &serde_json::Value) -> Result<Transcript, String> {
    if let Some(err) = value.get("error").and_then(|v| v.as_str()) {
        return Err(format!("engine: {err}"));
    }
    let text = value
        .get("text")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "engine answer has no text".to_string())?;
    Ok(Transcript {
        text: text.to_string(),
        language: value
            .get("language")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        ms: 0,
        model: None,
    })
}

fn request(
    port: u16,
    wav: &[u8],
    language: &str,
    prompt: Option<&str>,
) -> Result<Transcript, String> {
    let boundary = "----tfl7d3c1b9a";
    let body = inference_body(wav, language, prompt, boundary);
    let response = ureq::AgentBuilder::new()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .post(&format!("http://127.0.0.1:{port}/inference"))
        .set(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send_bytes(&body);
    let value: serde_json::Value = match response {
        Ok(r) => r.into_json().map_err(|e| format!("engine answer: {e}"))?,
        Err(ureq::Error::Status(code, r)) => {
            return Err(format!(
                "engine HTTP {code}: {}",
                r.into_string().unwrap_or_default()
            ))
        }
        Err(e) => return Err(format!("engine request failed: {e}")),
    };
    let mut t = parse_answer(&value)?;
    if t.language.is_none() && language != "auto" {
        t.language = Some(language.to_string());
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static LAUNCHES: AtomicUsize = AtomicUsize::new(0);

    /// A child that lives 30 s and never answers: an engine stuck in start.
    fn hanging(_: &EnginePaths, _: u16) -> Command {
        LAUNCHES.fetch_add(1, Ordering::SeqCst);
        let mut c = Command::new("ping");
        c.args(["-n", "30", "127.0.0.1"]);
        c
    }

    fn never(_: u16) -> bool {
        false
    }

    #[test]
    fn stop_does_not_wait_for_a_hanging_start() {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tfl-engine-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("whisper-server.exe"), b"").unwrap();
        std::fs::write(dir.join("model.bin"), b"").unwrap();
        let s = Settings {
            engine_dir: Some(dir.display().to_string()),
            model_path: Some(dir.join("model.bin").display().to_string()),
            ..Settings::default()
        };
        let e = Engine::with(Arc::new(EventBus::default()), dir.clone(), hanging, never);
        let (e1, s1) = (e.clone(), s.clone());
        let starter = std::thread::spawn(move || e1.ensure_running(&s1));
        std::thread::sleep(Duration::from_millis(300));
        // A second caller waits for the first start instead of launching again.
        let (e2, s2) = (e.clone(), s.clone());
        let waiter = std::thread::spawn(move || e2.ensure_running(&s2));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(LAUNCHES.load(Ordering::SeqCst), 1);
        let t = Instant::now();
        e.stop();
        assert!(
            t.elapsed() < Duration::from_millis(500),
            "stop blocked {:?}",
            t.elapsed()
        );
        assert!(starter.join().unwrap().unwrap_err().contains("stopped"));
        // The waiter woke up and started again; stop that one too.
        std::thread::sleep(Duration::from_millis(300));
        e.stop();
        assert!(waiter.join().unwrap().is_err());
        assert!(!e.is_running());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn background_request_never_starts_or_queues() {
        let e = Engine::new(Arc::new(EventBus::default()), std::env::temp_dir());
        let s = Settings::default();
        assert_eq!(
            e.transcribe_background(&s, &[0.0; 16], None).unwrap_err(),
            "engine not running"
        );
        {
            let mut g = e.lock();
            g.phase = Phase::Running;
            g.busy = 1;
        }
        assert_eq!(
            e.transcribe_background(&s, &[0.0; 16], None).unwrap_err(),
            "busy"
        );
        assert!(!e.is_idle());
        {
            let mut g = e.lock();
            g.busy = 0;
            g.background = true;
        }
        assert_eq!(
            e.transcribe_background(&s, &[0.0; 16], None).unwrap_err(),
            "busy"
        );
        e.lock().background = false;
        assert!(e.is_idle());
    }

    /// Minimal HTTP server answering every request with `body`.
    fn fake_http(body: &'static str) -> u16 {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in l.incoming().flatten() {
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        port
    }

    #[test]
    fn health_check_rejects_a_foreign_server() {
        assert!(!is_whisper_server(fake_http("hello from something else")));
        assert!(is_whisper_server(fake_http(
            "<html><head><title>Whisper.cpp Server</title></head></html>"
        )));
    }

    #[test]
    fn answer_parsing_and_prompt_field() {
        let v = serde_json::json!({"text": " hi", "language": "german", "segments": []});
        assert_eq!(
            parse_answer(&v).unwrap(),
            Transcript {
                text: " hi".into(),
                language: Some("german".into()),
                ms: 0,
                model: None,
            }
        );
        assert!(parse_answer(&serde_json::json!({"error": "x"})).is_err());
        let body = inference_body(b"", "auto", Some("Trispr, Codex"), "B");
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("name=\"prompt\"\r\n\r\nTrispr, Codex"));
        let body = inference_body(b"", "auto", Some("  "), "B");
        assert!(!String::from_utf8_lossy(&body).contains("prompt"));
    }

    #[test]
    fn backend_from_the_libraries() {
        let dir = std::env::temp_dir().join(format!("tfl-backend-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(backend_of(&dir), "unknown");
        std::fs::write(dir.join("whisper.dll"), b"").unwrap();
        assert_eq!(backend_of(&dir), "cpu");
        std::fs::write(dir.join("ggml-vulkan.dll"), b"").unwrap();
        assert_eq!(backend_of(&dir), "vulkan");
        std::fs::write(dir.join("ggml-cuda.dll"), b"").unwrap();
        assert_eq!(backend_of(&dir), "cuda");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wav_header_is_valid() {
        let w = encode_wav(&[0.0, 1.0, -1.0]);
        assert_eq!(w.len(), 44 + 6);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        assert_eq!(i16::from_le_bytes([w[46], w[47]]), 32767);
    }

    #[test]
    fn missing_engine_gives_one_clear_message() {
        let p = EnginePaths {
            exe: PathBuf::from(r"Z:\nope\whisper-server.exe"),
            model: PathBuf::from(r"Z:\nope\model.bin"),
        };
        let e = check_paths(&p).unwrap_err();
        assert!(e.starts_with("Speech engine not found"), "{e}");
    }

    #[test]
    fn pick_prefers_the_first_existing_path() {
        let here = std::env::temp_dir();
        let gone = PathBuf::from(r"Z:\gone");
        assert_eq!(
            pick([Some(gone.clone()), Some(here.clone())], |p| p.exists()),
            here
        );
        // Nothing exists: the first one, so the message names it.
        assert_eq!(pick([None, Some(gone.clone())], |p| p.exists()), gone);
        assert_eq!(pick([None, None], |p| p.exists()), PathBuf::new());
        assert!(check_paths(&EnginePaths {
            exe: PathBuf::new(),
            model: PathBuf::new()
        })
        .unwrap_err()
        .starts_with("Setup needed"));
    }

    /// The installed component (a module's answer) comes between the
    /// user's settings and the development default.
    #[test]
    fn module_answer_sits_between_settings_and_dev_default() {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        struct Answer(PathBuf);
        impl TextStages for Answer {
            fn has_stage(&self) -> bool {
                false
            }
            fn run(&self, t: &str) -> String {
                t.into()
            }
            fn resolve_path(&self, key: &str) -> Option<PathBuf> {
                (key == KEY_MODEL_PATH).then(|| self.0.clone())
            }
        }
        let dir = std::env::temp_dir().join(format!("tfl-hook-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let installed = dir.join("installed.bin");
        std::fs::write(&installed, b"x").unwrap();
        let hooks: Arc<dyn TextStages> = Arc::new(Answer(installed.clone()));
        let p = resolve_paths_with(&Settings::default(), Some(&hooks));
        assert_eq!(p.model, installed, "installed beats the dev default");
        let mine = dir.join("mine.bin");
        std::fs::write(&mine, b"x").unwrap();
        let s = Settings {
            model_path: Some(mine.display().to_string()),
            ..Settings::default()
        };
        assert_eq!(
            resolve_paths_with(&s, Some(&hooks)).model,
            mine,
            "the user's own path wins"
        );
        let s = Settings {
            model_path: Some(r"Z:\gone.bin".into()),
            ..Settings::default()
        };
        assert_eq!(
            resolve_paths_with(&s, Some(&hooks)).model,
            installed,
            "a dead setting falls through"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(not(feature = "dev-paths"))]
    #[test]
    fn without_dev_paths_a_fresh_machine_needs_setup() {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        let e = check_paths(&resolve_paths(&Settings::default())).unwrap_err();
        assert!(e.starts_with("Setup needed"), "{e}");
    }

    #[test]
    fn settings_paths_are_used() {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tfl-set-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("whisper-server.exe"), b"").unwrap();
        std::fs::write(dir.join("m.bin"), b"").unwrap();
        let s = Settings {
            engine_dir: Some(dir.display().to_string()),
            model_path: Some(dir.join("m.bin").display().to_string()),
            ..Settings::default()
        };
        let p = resolve_paths(&s);
        assert_eq!(p.exe, dir.join("whisper-server.exe"));
        assert_eq!(p.model, dir.join("m.bin"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
