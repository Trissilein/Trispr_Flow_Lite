//! `whisper-server` as a child process.
//!
//! Started lazily (first key press warms it), on its own port, tied to the
//! app by a Job Object, stopped after `engine_idle_timeout_s` so VRAM returns
//! to 0. The idle watcher thread exists only while the server runs.

use crate::core::audio::TARGET_RATE;
use crate::core::events::{Event, EventBus};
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

/// Development defaults until the downloader (PLAN step 3) exists.
const DEV_ENGINE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../spikes/rt195/vulkan");
const DEV_MODEL: &str = r"D:\GIT\whisper.cpp\models\ggml-large-v3-turbo.bin";

#[derive(Clone, Debug, PartialEq)]
pub struct EnginePaths {
    pub exe: PathBuf,
    pub model: PathBuf,
}

/// Env (`TFL_ENGINE_DIR`, `TFL_MODEL`) beats settings beats the dev default.
pub fn resolve_paths(s: &Settings) -> EnginePaths {
    let pick = |env: &str, setting: &Option<String>, dev: &str| -> PathBuf {
        std::env::var(env)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| setting.clone().filter(|v| !v.trim().is_empty()))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(dev))
    };
    EnginePaths {
        exe: pick("TFL_ENGINE_DIR", &s.engine_dir, DEV_ENGINE_DIR).join("whisper-server.exe"),
        model: pick("TFL_MODEL", &s.model_path, DEV_MODEL),
    }
}

/// One clear sentence when something is missing.
pub fn check_paths(p: &EnginePaths) -> Result<(), String> {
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

struct Inner {
    child: Option<Child>,
    paths: Option<EnginePaths>,
    port: u16,
    last_used: Instant,
    busy: usize,
    generation: u64,
}

pub struct Engine {
    inner: Mutex<Inner>,
    wake: Condvar,
    bus: Arc<EventBus>,
    log_dir: PathBuf,
}

impl Engine {
    pub fn new(bus: Arc<EventBus>, log_dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                child: None,
                paths: None,
                port: 0,
                last_used: Instant::now(),
                busy: 0,
                generation: 0,
            }),
            wake: Condvar::new(),
            bus,
            log_dir,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_running(&self) -> bool {
        self.lock().child.is_some()
    }

    /// Start in the background so model loading overlaps with speaking.
    pub fn warm_async(self: &Arc<Self>, settings: Settings) {
        let me = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = me.ensure_running(&settings) {
                log::warn!("engine: warm-up failed: {e}");
            }
        });
    }

    /// Returns the port of a running, healthy server. Blocks while it starts.
    pub fn ensure_running(self: &Arc<Self>, settings: &Settings) -> Result<u16, String> {
        let paths = resolve_paths(settings);
        let mut g = self.lock();
        g.last_used = Instant::now();
        if let Some(child) = g.child.as_mut() {
            let alive = matches!(child.try_wait(), Ok(None));
            if alive && g.paths.as_ref() == Some(&paths) {
                return Ok(g.port);
            }
            log::info!("engine: restarting (exited or paths changed)");
            Self::kill(&mut g);
        }
        check_paths(&paths)?;
        let port = free_port();
        let log_path = self.log_dir.join("whisper-server.log");
        let _ = std::fs::create_dir_all(&self.log_dir);
        let log_file = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
        let started = Instant::now();
        let mut cmd = Command::new(&paths.exe);
        cmd.arg("-m")
            .arg(&paths.model)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .current_dir(paths.exe.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::null())
            .stdout(log_file.try_clone().map_err(|e| e.to_string())?)
            .stderr(log_file);
        platform::hide_console(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Speech engine could not start: {e}"))?;
        platform::assign_to_job(&child);
        log::info!("engine: started pid {} on port {port}", child.id());

        // Health: the server binds its port only after the model is loaded.
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!(
                    "Speech engine stopped during start ({status}). Last log lines: {}",
                    log_tail(&log_path)
                ));
            }
            if http_get_ok(port) {
                break;
            }
            if started.elapsed() > START_TIMEOUT {
                let _ = child.kill();
                return Err("Speech engine did not answer within 90 s.".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        log::info!(
            "engine: listening after {} ms",
            started.elapsed().as_millis()
        );
        // The first inference compiles GPU kernels (about 2.6 s on Vulkan, measured
        // with jfk.wav). Pay it here, while the user is still speaking.
        let silence = vec![0.0f32; TARGET_RATE as usize];
        if let Err(e) = request(port, &encode_wav(&silence), "en") {
            log::warn!("engine: warm-up request failed: {e}");
        }
        log::info!("engine: ready after {} ms", started.elapsed().as_millis());
        g.child = Some(child);
        g.paths = Some(paths);
        g.port = port;
        g.generation += 1;
        g.last_used = Instant::now();
        let generation = g.generation;
        drop(g);
        self.bus.publish(Event::Engine { running: true });
        self.spawn_idle_watch(generation, settings.engine_idle_timeout_s);
        Ok(port)
    }

    /// Wakes only at the idle deadline; ends with the server.
    fn spawn_idle_watch(self: &Arc<Self>, generation: u64, timeout_s: u32) {
        let me = self.clone();
        let timeout = Duration::from_secs(timeout_s as u64);
        std::thread::spawn(move || {
            let mut g = me.lock();
            loop {
                if g.generation != generation || g.child.is_none() {
                    return;
                }
                let idle = g.last_used.elapsed();
                if g.busy == 0 && idle >= timeout {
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
    }

    fn kill(g: &mut Inner) {
        if let Some(mut child) = g.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        g.paths = None;
    }

    pub fn stop(&self) {
        let was = {
            let mut g = self.lock();
            let was = g.child.is_some();
            Self::kill(&mut g);
            was
        };
        self.wake.notify_all();
        if was {
            self.bus.publish(Event::Engine { running: false });
        }
    }

    /// 16 kHz mono in, raw transcript out.
    pub fn transcribe(
        self: &Arc<Self>,
        settings: &Settings,
        samples: &[f32],
    ) -> Result<String, String> {
        let port = self.ensure_running(settings)?;
        self.lock().busy += 1;
        let result = request(port, &encode_wav(samples), &settings.language);
        let mut g = self.lock();
        g.busy -= 1;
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

/// Any HTTP answer means the server is up.
fn http_get_ok(port: u16) -> bool {
    let r = ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(500))
        .build()
        .get(&format!("http://127.0.0.1:{port}/"))
        .call();
    matches!(r, Ok(_) | Err(ureq::Error::Status(..)))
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

fn request(port: u16, wav: &[u8], language: &str) -> Result<String, String> {
    let boundary = "----tfl7d3c1b9a";
    let mut body = Vec::with_capacity(wav.len() + 1024);
    let _ = write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(b"\r\n");
    // Deterministic, no timestamps, no fallback loops: lowest latency for short takes.
    for (name, value) in [
        ("response_format", "json"),
        ("language", language),
        ("no_timestamps", "true"),
        ("temperature", "0.0"),
        ("temperature_inc", "0.0"),
        ("best_of", "1"),
        ("suppress_nst", "true"),
    ] {
        let _ = write!(
            body,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    let _ = write!(body, "--{boundary}--\r\n");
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
    if let Some(err) = value.get("error").and_then(|v| v.as_str()) {
        return Err(format!("engine: {err}"));
    }
    value
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| "engine answer has no text".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn settings_paths_are_used() {
        let s = Settings {
            engine_dir: Some(r"C:\e".into()),
            model_path: Some(r"C:\m.bin".into()),
            ..Settings::default()
        };
        if std::env::var_os("TFL_ENGINE_DIR").is_none() && std::env::var_os("TFL_MODEL").is_none() {
            let p = resolve_paths(&s);
            assert_eq!(p.exe, PathBuf::from(r"C:\e\whisper-server.exe"));
            assert_eq!(p.model, PathBuf::from(r"C:\m.bin"));
        }
    }
}
