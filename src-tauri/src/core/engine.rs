//! `whisper-server` as a child process: started lazily (the key press warms
//! it), stopped after `engine_idle_timeout_s` so VRAM returns to 0. The lock
//! is never held while the server starts or answers; a generation counter
//! tells a start that `stop` overtook it. Self-healing (docs/ARCHITECTURE.md,
//! "Engine failures"): a failed dictation request restarts the server once
//! and sends the same audio again; an exit watcher marks a server that ended
//! by itself as stopped at once. Background requests never restart.

use crate::core::audio::TARGET_RATE;
use crate::core::events::{EngineStatus, Event, EventBus};
use crate::core::paths::{PathInUse, Source};
use crate::core::pipeline::TextStages;
use crate::core::settings::Settings;
use crate::core::{child, errors, platform, spawn_or_log, Lock};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Preferred port. The old app uses 8178; both run side by side.
pub const PREFERRED_PORT: u16 = 8231;
const START_TIMEOUT: Duration = Duration::from_secs(90);
/// Request time limit: this plus the audio length, at most `REQUEST_MAX`.
/// 11 s of audio take 0.13 s on an RTX 5070 Ti, a cold shader cache 2.8 s.
const REQUEST_BASE: Duration = Duration::from_secs(15);
const REQUEST_MAX: Duration = Duration::from_secs(120);

/// Time limit for one request with `samples` of 16 kHz audio.
pub fn request_timeout(samples: usize) -> Duration {
    let audio = Duration::from_millis(samples as u64 * 1000 / TARGET_RATE as u64);
    (REQUEST_BASE + audio).min(REQUEST_MAX)
}

/// A start that `stop` overtook.
const STOPPED: &str = "Speech engine was stopped while it started.";

/// The message after the restart did not help either.
pub const RESTART_FAILED: &str = "The speech engine stopped working and could not be restarted. Try again; if it keeps failing, quit and restart Trispr Flow Lite.";
/// The build PC's paths (feature `dev-paths`, not in `default`; `npm run app`
/// adds it, `npm run bundle` is built without it).
#[cfg(feature = "dev-paths")]
const DEV: Option<(&str, &str)> = Some((
    concat!(env!("CARGO_MANIFEST_DIR"), "/../spikes/rt195/vulkan"),
    r"D:\GIT\whisper.cpp\models\ggml-large-v3-turbo.bin",
));
#[cfg(not(feature = "dev-paths"))]
const DEV: Option<(&str, &str)> = None;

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
/// Each candidate carries where it comes from.
fn pick(
    candidates: impl IntoIterator<Item = Option<(PathBuf, Source)>>,
    exists: impl Fn(&PathBuf) -> bool,
) -> (PathBuf, Source) {
    let all: Vec<(PathBuf, Source)> = candidates.into_iter().flatten().collect();
    all.iter()
        .find(|(p, _)| exists(p))
        .or_else(|| all.first())
        .map(|(p, s)| (crate::core::paths::normalize(p), *s))
        .unwrap_or_default()
}

/// Folder of the engine the installer ships (Tauri `bundle.resources`, `tools/fetch-engine.mjs`): `engine\` next to
/// the exe. Also where a `cargo build` copies it, so a developer build finds it too.
const BUNDLED: &str = "engine";

/// The shipped engine folder when it holds the server. Next to the exe, not through the Tauri resolver: the
/// installer's `--setup` and the self-tests run without an app handle.
pub fn bundled_dir() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.join(BUNDLED);
    dir.join("whisper-server.exe").is_file().then_some(dir)
}

/// Env (`TFL_ENGINE_DIR`, `TFL_MODEL`; dev builds only), settings, a module's answer (the updater's components), the
/// engine shipped with the app (folder only), the development default: the first that exists.
pub fn resolve_paths_with(s: &Settings, hooks: Option<&Arc<dyn TextStages>>) -> EnginePaths {
    resolve_sources(s, hooks).0
}

/// `resolve_paths_with` and where the folder and the model come from.
pub fn resolve_sources(
    s: &Settings,
    hooks: Option<&Arc<dyn TextStages>>,
) -> (EnginePaths, Source, Source) {
    sources_with(s, hooks, bundled_dir())
}

/// `resolve_sources` with the shipped engine folder given (tests).
fn sources_with(
    s: &Settings,
    hooks: Option<&Arc<dyn TextStages>>,
    bundled: Option<PathBuf>,
) -> (EnginePaths, Source, Source) {
    let hook = |key: &str| hooks.and_then(|h| h.resolve_path(key));
    let (dev, own, module) = (Source::Dev, Source::Own, Source::Provided);
    let tag = |p: Option<PathBuf>, s: Source| p.map(|p| (p, s));
    let (dir, dir_src) = pick(
        [
            tag(non_empty(crate::core::dev_env("TFL_ENGINE_DIR")), dev),
            tag(non_empty(s.engine_dir.clone()), own),
            tag(hook(KEY_ENGINE_DIR), module),
            tag(bundled, Source::Bundled),
            tag(DEV.map(|d| d.0.into()), dev),
        ],
        |d| d.join("whisper-server.exe").is_file(),
    );
    let (model, model_src) = pick(
        [
            tag(non_empty(crate::core::dev_env("TFL_MODEL")), dev),
            tag(non_empty(s.model_path.clone()), own),
            tag(hook(KEY_MODEL_PATH), module),
            tag(DEV.map(|d| d.1.into()), dev),
        ],
        |m| m.is_file(),
    );
    let exe = (!dir.as_os_str().is_empty()).then(|| dir.join("whisper-server.exe"));
    let paths = EnginePaths {
        exe: exe.unwrap_or_default(),
        model,
    };
    (paths, dir_src, model_src)
}

/// Without module answers: env, settings, development default.
pub fn resolve_paths(s: &Settings) -> EnginePaths {
    resolve_paths_with(s, None)
}

/// One clear sentence when something is missing.
pub fn check_paths(p: &EnginePaths) -> Result<(), String> {
    // Name only what is missing (an installed model with no engine is not "engine and model").
    match (p.exe.as_os_str().is_empty(), p.model.as_os_str().is_empty()) {
        (true, true) => {
            return Err(
                "Speech engine and model not installed. Open the settings to download them.".into(),
            )
        }
        (true, false) => {
            return Err("Speech engine not installed. Open the settings to download it.".into())
        }
        (false, true) => {
            return Err("Speech model not installed. Open the settings to download it.".into())
        }
        _ => {}
    }
    if !p.exe.is_file() {
        return Err(format!(
            "Speech engine not found at {}. A virus scanner may have removed it: open Settings, Storage and use Check and repair (or set engine_dir).",
            p.exe.display()
        ));
    }
    if !p.model.is_file() {
        return Err(format!(
            "Speech model not found at {}. Set model_path in settings.",
            p.model.display()
        ));
    }
    Ok(())
}

/// STATUS_DLL_NOT_FOUND: the exe needs a library this PC does not have.
const DLL_NOT_FOUND: u32 = 0xC000_0135;
/// Where the Microsoft Visual C++ runtime comes from; the browser opens it, the app never downloads or runs it.
pub const VC_RUNTIME_URL: &str = "https://aka.ms/vs/17/release/vc_redist.x64.exe";
const VC_MISSING: &str = "the Microsoft Visual C++ runtime is missing";
pub const NO_VULKAN: &str = "No graphics driver with Vulkan found. Install the driver of your graphics card (NVIDIA, AMD, Intel), then restart the app.";

/// What a PC must have for the speech engine and the refinement runtime to start.
pub struct Host {
    pub vulkan: bool,
    pub vc_runtime: bool,
}

fn system32() -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    Path::new(&root).join("System32")
}

/// The loader file, not a device: a GPU without a Vulkan driver still fails at the engine self-test.
fn vulkan_in(dir: &Path) -> bool {
    dir.join("vulkan-1.dll").is_file()
}

pub fn vulkan_present() -> bool {
    vulkan_in(&system32())
}

/// ggml's devices in `whisper-server --help`: `ggml_vulkan: 1 = NVIDIA RTX ... | uma: 0 | ...`, as (index, name, integrated).
fn vk_devices(help: &str) -> impl Iterator<Item = (u32, &str, bool)> {
    help.lines().filter_map(|l| {
        let (idx, rest) = l.split_once("ggml_vulkan:")?.1.split_once(" = ")?;
        let (name, props) = rest.split_once(" |")?;
        Some((idx.trim().parse().ok()?, name, props.contains("uma: 1")))
    })
}

/// Index of the first device with its own memory (not an integrated GPU).
fn dedicated_index(help: &str) -> Option<u32> {
    vk_devices(help).find(|d| !d.2).map(|d| d.0)
}

/// Both servers use device 0 or split over all of them: on a notebook with an Intel and an NVIDIA GPU the slow
/// one. Pin the dedicated GPU, found with one `--help` run per process; no change when there is none, the run
/// fails, or the user set the variable.
pub fn pin_gpu(cmd: &mut Command) {
    const VAR: &str = "GGML_VK_VISIBLE_DEVICES";
    static PICK: OnceLock<Option<String>> = OnceLock::new();
    let pick = PICK.get_or_init(|| {
        let exe = bundled_dir().or_else(|| DEV.map(|d| d.0.into()))?;
        let mut help = Command::new(exe.join("whisper-server.exe"));
        help.arg("--help").current_dir(&exe);
        platform::hide_console(&mut help);
        let out = help.output().ok()?;
        let help = String::from_utf8_lossy(&[out.stderr, out.stdout].concat()).into_owned();
        let idx = dedicated_index(&help);
        let name = vk_devices(&help)
            .find(|d| Some(d.0) == idx)
            .map_or("none dedicated", |d| d.1);
        log::info!("gpu: {name}");
        idx.map(|i| i.to_string())
    });
    if let (Some(i), None) = (pick, std::env::var_os(VAR)) {
        cmd.env(VAR, i);
    }
}

/// The three libraries the packs link, each in one of `dirs` (the system folder, or next to the exe).
fn vc_runtime_in(dirs: &[&Path]) -> bool {
    ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"]
        .iter()
        .all(|f| dirs.iter().any(|d| d.join(f).is_file()))
}

impl Host {
    pub fn probe(exe_dir: Option<&Path>) -> Host {
        let sys = system32();
        let dirs: Vec<&Path> = [Some(sys.as_path()), exe_dir]
            .into_iter()
            .flatten()
            .collect();
        Host {
            vulkan: vulkan_in(&sys),
            vc_runtime: vc_runtime_in(&dirs),
        }
    }
}

/// Plain words for a runtime that ended at once with "a library is missing"; `None` for any other exit.
pub fn explain_exit(who: &str, code: Option<i32>, host: &Host) -> Option<String> {
    if code? as u32 != DLL_NOT_FOUND {
        return None;
    }
    Some(if !host.vulkan {
        NO_VULKAN.into()
    } else if !host.vc_runtime {
        format!("The {who} cannot start: {VC_MISSING}.")
    } else {
        format!("The {who} cannot start: one of its files is missing (a virus scanner may have removed it). Open Settings, Storage and use Check and repair.")
    })
}

/// A runtime that ended during its start: the plain words when the cause is known (`full`, with the log lines,
/// goes to the log), else `full` itself.
pub fn start_failure(
    who: &str,
    status: ExitStatus,
    exe_dir: Option<&Path>,
    full: String,
) -> String {
    match explain_exit(who, status.code(), &Host::probe(exe_dir)) {
        Some(plain) => {
            log::warn!("{who}: {full}");
            plain
        }
        None => full,
    }
}

/// An error that `explain_exit` made: it needs no wrapper sentence.
pub fn is_plain(e: &str) -> bool {
    e == NO_VULKAN || e.contains(" cannot start: ")
}

/// The one that has a fix button: the Visual C++ runtime.
pub fn runtime_missing(e: &str) -> bool {
    e.contains(VC_MISSING)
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
    /// The engine folder and the model file with where each comes from.
    pub in_use: Vec<PathInUse>,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Stopped,
    Starting,
    Running,
}

#[derive(Default)]
struct Inner {
    phase: Phase,
    child: Option<Child>,
    paths: Option<EnginePaths>,
    port: u16,
    /// `http://127.0.0.1:<port>/<random path>`: the server answers only below
    /// this path, so a program that cannot read our command line cannot use it.
    base: String,
    last_used: Option<Instant>,
    /// Seconds without a request until the idle watcher stops the server.
    idle_s: u32,
    /// Dictation requests in progress or waiting for the engine.
    busy: usize,
    /// One background request (live transcript) in flight.
    background: bool,
    /// Bumped by every start and stop; a start that sees a newer one gives up.
    generation: u64,
    /// The server ended by itself (or was found dead) since the last
    /// dictation; that dictation counts the start as a restart.
    crashed: bool,
    /// Readiness as last published (`None` until the first check); the sentence goes with `Missing` and `Failed`.
    status: Option<(EngineStatus, Option<String>)>,
    /// The paths of the last successful start: a check with the same paths starts nothing again.
    warmed: Option<EnginePaths>,
}

/// Builds the server command (paths, port, request path); replaced in tests.
type Launcher = Arc<dyn Fn(&EnginePaths, u16, &str) -> Command + Send + Sync>;
/// True when (base, port, child pid) answers as our server; replaced in tests.
type Probe = fn(&str, u16, u32) -> bool;
/// One `/inference` request (base, wav, language, prompt, start temperature, time limit); replaced in tests.
type Requester = Arc<
    dyn Fn(&str, &[u8], &str, Option<&str>, f32, Duration) -> Result<Transcript, String>
        + Send
        + Sync,
>;

/// The repeated-words guard's second try: hotter than the first, so the decoder leaves its loop.
pub const RETRY_TEMPERATURE: f32 = 0.4;

pub struct Engine {
    inner: Mutex<Inner>,
    wake: Condvar,
    bus: Arc<EventBus>,
    log_dir: PathBuf,
    launcher: Launcher,
    probe: Probe,
    request: Requester,
}

fn whisper_command(paths: &EnginePaths, port: u16, token: &str) -> Command {
    let mut cmd = Command::new(&paths.exe);
    cmd.arg("-m")
        .arg(&paths.model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        // Moves `/inference`, `/load` and the page below a path only we know.
        .args(["--request-path", &format!("/{token}")])
        .current_dir(paths.exe.parent().unwrap_or(Path::new(".")));
    pin_gpu(&mut cmd);
    cmd
}

impl Engine {
    pub fn new(bus: Arc<EventBus>, log_dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::default(),
            wake: Condvar::new(),
            bus,
            log_dir,
            launcher: Arc::new(whisper_command),
            probe: is_our_server,
            request: Arc::new(post_inference),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.locked()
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
        let (paths, dir_src, model_src) = resolve_sources(settings, self.bus.stages());
        let dir = paths.exe.parent().filter(|d| !d.as_os_str().is_empty());
        let folder = dir.unwrap_or(Path::new(""));
        EngineInfo {
            version: "unknown".into(),
            backend: dir.map(backend_of).unwrap_or("unknown"),
            engine_dir: dir.map(|d| d.display().to_string()),
            model: file_name(&paths.model),
            in_use: vec![
                PathInUse::new("Whisper engine", folder, dir_src, paths.exe.is_file()),
                PathInUse::new(
                    "Speech model",
                    &paths.model,
                    model_src,
                    paths.model.is_file(),
                ),
            ],
            running,
            port: running.then_some(port),
        }
    }

    /// No request in flight (or not running). For the updater: swap only then.
    pub fn is_idle(&self) -> bool {
        let g = self.lock();
        g.phase != Phase::Running || (g.busy == 0 && !g.background)
    }

    /// Start in the background so model loading overlaps with speaking.
    pub fn warm_async(self: &Arc<Self>, settings: Settings) {
        let me = self.clone();
        spawn_or_log("engine-warm", move || {
            if let Err(e) = me.ensure_running(&settings) {
                log::warn!("engine: warm-up failed: {e}");
            }
        });
    }

    /// Why a take cannot start: the sentence when the engine or the model is not there, `None` when both are.
    /// Looks at the files now (a few stats), not at the last published status.
    pub fn missing(&self, settings: &Settings) -> Option<String> {
        check_paths(&self.paths(settings)).err()
    }

    /// Readiness as last published; `None` before the first check.
    pub fn status(&self) -> Option<(EngineStatus, Option<String>)> {
        self.lock().status.clone()
    }

    /// App start and after a settings change (no timer): check the files and publish `Missing`, or, when they are
    /// there and no start has used these paths yet (or the last one failed), start the server once in the
    /// background (`Ready` or `Failed` follows). Off the caller's thread: a module answers the paths.
    pub fn check_ready_async(self: &Arc<Self>, settings: Settings) {
        let me = self.clone();
        spawn_or_log("engine-check", move || {
            let paths = me.paths(&settings);
            if let Err(e) = check_paths(&paths) {
                me.set_status(EngineStatus::Missing, Some(e));
                return;
            }
            let fresh = {
                let g = me.lock();
                g.warmed.as_ref() == Some(&paths)
                    && matches!(g.status, Some((EngineStatus::Ready, _)))
            };
            if !fresh {
                if let Err(e) = me.ensure_running(&settings) {
                    log::warn!("engine: readiness check failed: {e}");
                }
            }
        });
    }

    /// Publish a changed readiness; the same one again says nothing.
    fn set_status(&self, status: EngineStatus, message: Option<String>) {
        {
            let mut g = self.lock();
            let now = Some((status, message.clone()));
            if g.status == now {
                return;
            }
            g.status = now;
        }
        log::info!("engine: {status:?}");
        self.bus.publish(Event::EngineStatus { status, message });
    }

    /// `start_or_reuse` that also tells the UI what came of it: `Ready`, `Missing` (a file is gone) or `Failed`.
    pub fn ensure_running(self: &Arc<Self>, settings: &Settings) -> Result<String, String> {
        let result = self.start_or_reuse(settings);
        match &result {
            Ok(_) => {
                self.lock().warmed = Some(self.paths(settings));
                self.set_status(EngineStatus::Ready, None);
            }
            // A stop that overtook the start says nothing about the engine.
            Err(e) if e == STOPPED => {}
            Err(e) => match self.missing(settings) {
                Some(m) => self.set_status(EngineStatus::Missing, Some(m)),
                None => self.set_status(EngineStatus::Failed, Some(e.clone())),
            },
        }
        result
    }

    /// Returns the base URL of a running, healthy server. Blocks while it
    /// starts, without holding the lock.
    fn start_or_reuse(self: &Arc<Self>, settings: &Settings) -> Result<String, String> {
        let paths = self.paths(settings);
        let mut g = self.lock();
        while g.phase == Phase::Starting {
            g = self.wake.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        if g.phase == Phase::Running {
            let alive = g
                .child
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
            if alive && g.paths.as_ref() == Some(&paths) {
                g.last_used = Some(Instant::now());
                return Ok(g.base.clone());
            }
            if alive {
                log::info!("engine: restarting (paths changed)");
            } else {
                log::warn!("engine: the server is gone, starting it again");
                g.crashed = true;
            }
            Self::kill(&mut g);
        }
        check_paths(&paths)?;
        let port = child::free_port(PREFERRED_PORT)?;
        let token = platform::random_token()?;
        let base = format!("http://127.0.0.1:{port}/{token}");
        let log_path = self.log_dir.join("whisper-server.log");
        let started = Instant::now();
        let child = child::spawn_logged(
            (self.launcher)(&paths, port, &token),
            &log_path,
            "Speech engine",
        )?;
        log::info!("engine: started pid {} on port {port}", child.id());
        g.generation += 1;
        let generation = g.generation;
        self.spawn_exit_watch(&child, generation);
        g.child = Some(child);
        g.paths = Some(paths);
        g.port = port;
        g.base = base.clone();
        g.phase = Phase::Starting;
        drop(g);

        let ready = self.wait_ready(generation, (port, &base), &log_path, started);

        let mut g = self.lock();
        if g.generation != generation {
            return Err(STOPPED.into());
        }
        match ready {
            Ok(()) => {
                g.phase = Phase::Running;
                g.last_used = Some(Instant::now());
                g.idle_s = settings.engine_idle_timeout_s;
                drop(g);
                self.wake.notify_all();
                log::info!("engine: ready after {} ms", started.elapsed().as_millis());
                self.bus.publish(Event::Engine { running: true });
                self.spawn_idle_watch(generation);
                Ok(base)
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
        (port, base): (u16, &str),
        log_path: &Path,
        started: Instant,
    ) -> Result<(), String> {
        let stopped = || Err(STOPPED.to_string());
        loop {
            let pid = {
                let mut g = self.lock();
                if g.generation != generation {
                    return stopped();
                }
                match g.child.as_mut().map(Child::try_wait) {
                    Some(Ok(None)) => {}
                    Some(Ok(Some(status))) => {
                        let dir = g.paths.as_ref().and_then(|p| p.exe.parent());
                        let full = format!(
                            "Speech engine stopped during start ({status}). Last log lines: {}",
                            child::log_tail(log_path)
                        );
                        return Err(start_failure("speech engine", status, dir, full));
                    }
                    _ => return stopped(),
                }
                g.child.as_ref().map_or(0, Child::id)
            };
            // The server binds its port only after the model is loaded.
            if (self.probe)(base, port, pid) {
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
        // The first inference compiles GPU kernels (2.8 s with a cold shader
        // cache): paid here, while the user still speaks. A stop fails it fast.
        let silence = vec![0.0f32; TARGET_RATE as usize];
        let limit = request_timeout(silence.len());
        if let Err(e) = (self.request)(base, &encode_wav(&silence), "en", None, 0.0, limit) {
            log::warn!("engine: warm-up request failed: {e}");
        }
        Ok(())
    }

    /// Wakes only at the idle deadline; ends with the server.
    fn spawn_idle_watch(self: &Arc<Self>, generation: u64) {
        let me = self.clone();
        spawn_or_log("engine-idle", move || {
            let mut g = me.lock();
            loop {
                if g.generation != generation || g.phase != Phase::Running {
                    return;
                }
                let timeout = Duration::from_secs(g.idle_s as u64);
                let idle = g.last_used.map_or(Duration::ZERO, |t| t.elapsed());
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
    }

    /// Blocks on the child's exit (no polling): a server that ends by itself
    /// while it counts as running is marked stopped at once.
    fn spawn_exit_watch(self: &Arc<Self>, child: &Child, generation: u64) {
        let Some(exit) = platform::process_exit(child) else {
            log::warn!("engine: cannot watch the server process; a crash shows at the next use");
            return;
        };
        let me = self.clone();
        spawn_or_log("engine-exit", move || {
            exit.wait();
            let mut g = me.lock();
            // A stop, a restart or a start that is still checking the child: not ours.
            if g.generation != generation || g.phase != Phase::Running {
                return;
            }
            log::warn!("engine: the server ended by itself");
            Self::kill(&mut g);
            g.crashed = true;
            drop(g);
            me.wake.notify_all();
            me.bus.publish(Event::Engine { running: false });
        });
    }

    fn kill(g: &mut Inner) {
        if let Some(mut child) = g.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        g.paths = None;
        g.phase = Phase::Stopped;
    }

    /// Self-test `--kill-engine`: end the server process hard, as a crash
    /// or a driver reset would, without telling the engine.
    pub fn kill_child_for_test(&self) {
        if let Some(c) = self.lock().child.as_mut() {
            let _ = c.kill();
        }
    }

    /// `engine_idle_timeout_s` changed: a running engine follows it at once.
    pub fn set_idle_timeout(&self, s: u32) {
        self.lock().idle_s = s;
        self.wake.notify_all();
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

    /// Dictation request: starts the engine when needed and has priority,
    /// healing a broken server; `on_restart` for each restart (one after a
    /// failed request, one for a server that had ended).
    pub fn transcribe_with(
        self: &Arc<Self>,
        settings: &Settings,
        samples: &[f32],
        prompt: Option<&str>,
        on_restart: &dyn Fn(),
    ) -> Result<Transcript, String> {
        self.transcribe_at(settings, samples, prompt, 0.0, on_restart)
    }

    /// `transcribe_with` starting at `temperature` (the guard's second try).
    pub fn transcribe_at(
        self: &Arc<Self>,
        settings: &Settings,
        samples: &[f32],
        prompt: Option<&str>,
        temperature: f32,
        on_restart: &dyn Fn(),
    ) -> Result<Transcript, String> {
        self.lock().busy += 1;
        let result = self.heal_request(settings, samples, prompt, temperature, on_restart);
        let mut g = self.lock();
        g.busy -= 1;
        g.last_used = Some(Instant::now());
        let model = g.paths.as_ref().and_then(|p| file_name(&p.model));
        result.map(|t| Transcript { model, ..t })
    }

    /// One request; on failure one restart and the same audio again. A start
    /// that fails (setup missing, engine refuses to start) is not retried.
    fn heal_request(
        self: &Arc<Self>,
        settings: &Settings,
        samples: &[f32],
        prompt: Option<&str>,
        temperature: f32,
        on_restart: &dyn Fn(),
    ) -> Result<Transcript, String> {
        let wav = encode_wav(samples);
        let limit = request_timeout(samples.len());
        let send = |base: String| {
            let t = Instant::now();
            let mut r =
                (self.request)(&base, &wav, &settings.language, prompt, temperature, limit)?;
            r.ms = t.elapsed().as_millis() as u64;
            Ok::<_, String>(r)
        };
        let base = self.ensure_running(settings)?;
        if std::mem::take(&mut self.lock().crashed) {
            on_restart();
        }
        let first = match send(base) {
            Ok(t) => return Ok(t),
            Err(e) => e,
        };
        log::warn!("engine: request failed ({first}); restarting the engine once");
        on_restart();
        self.stop();
        let second = self.ensure_running(settings).and_then(send);
        if let Err(e) = &second {
            log::warn!("engine: failed again after the restart ({e})");
            self.stop();
        }
        self.lock().crashed = false;
        second.map_err(|e| format!("{RESTART_FAILED} ({e})"))
    }

    /// For modules (live transcript): never starts, queues or restarts the
    /// engine; `Err("busy")` while a dictation request or another background
    /// request runs. A dictation waits for at most one background request.
    pub fn transcribe_background(
        &self,
        settings: &Settings,
        samples: &[f32],
        prompt: Option<&str>,
    ) -> Result<Transcript, String> {
        let base = {
            let mut g = self.lock();
            if g.phase != Phase::Running {
                return Err("engine not running".into());
            }
            if g.busy > 0 || g.background {
                return Err("busy".into());
            }
            g.background = true;
            g.base.clone()
        };
        let (wav, limit) = (encode_wav(samples), request_timeout(samples.len()));
        let result = (self.request)(&base, &wav, &settings.language, prompt, 0.0, limit);
        let mut g = self.lock();
        g.background = false;
        g.last_used = Some(Instant::now());
        let model = g.paths.as_ref().and_then(|p| file_name(&p.model));
        result.map(|t| Transcript { model, ..t })
    }
}

/// Our child holds the port and whisper-server's own page answers. While the
/// model loads the port is free: a program that binds it first (our child then
/// exits on the failed bind, seen in `wait_ready`) must get no request at all.
fn is_our_server(base: &str, port: u16, pid: u32) -> bool {
    child::owns_port(pid, port) && is_whisper_server(base)
}

/// whisper-server's own page answers.
pub fn is_whisper_server(base: &str) -> bool {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(500))
        .build()
        .get(&format!("{base}/"))
        .call()
        .ok()
        .and_then(|r| r.into_string().ok())
        .is_some_and(|body| body.to_lowercase().contains("whisper.cpp server"))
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
fn inference_body(
    wav: &[u8],
    language: &str,
    prompt: Option<&str>,
    temperature: f32,
    boundary: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav.len() + 1024);
    let _ = write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(b"\r\n");
    let prompt = prompt.map(str::trim).filter(|p| !p.is_empty());
    // With timestamps: without them whisper jumps a fixed 30 s and loses the
    // words at the border. The temperature fallback is on (whisper's default
    // entropy and log probability limits): a decoder that loops inside a 30 s
    // window leaves it at a higher temperature. Not verbose_json: it names the
    // language but costs 35 to 45 ms per request (jfk.wav).
    let temperature = format!("{temperature:.1}");
    let fields = [
        ("response_format", "json"),
        ("language", language),
        ("no_timestamps", "false"),
        ("temperature", temperature.as_str()),
        ("temperature_inc", "0.2"),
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
    let get = |key: &str| value.get(key).and_then(serde_json::Value::as_str);
    if let Some(err) = get("error") {
        log::warn!("engine: the server reported: {err}");
        return Err("the speech engine reported an error".into());
    }
    let text = get("text").ok_or("the speech engine answered without text")?;
    Ok(Transcript {
        text: text.to_string(),
        language: get("language").map(str::to_string),
        ms: 0,
        model: None,
    })
}

/// One `POST /inference` to a running whisper-server (also the updater's self-test).
pub fn post_inference(
    base: &str,
    wav: &[u8],
    language: &str,
    prompt: Option<&str>,
    temperature: f32,
    limit: Duration,
) -> Result<Transcript, String> {
    let boundary = "----tfl7d3c1b9a";
    let body = inference_body(wav, language, prompt, temperature, boundary);
    let response = ureq::AgentBuilder::new()
        .timeout(limit)
        .build()
        .post(&format!("{base}/inference"))
        .set(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send_bytes(&body);
    // English sentences for the user; library and system text only to the log.
    let reply = response.map_err(|e| {
        log::warn!("engine: request failed: {e}");
        format!("speech engine request failed: {}", errors::http_reason(&e))
    })?;
    let value: serde_json::Value = reply.into_json().map_err(|e| {
        log::warn!("engine: unreadable answer: {e}");
        "the speech engine sent an unreadable answer".to_string()
    })?;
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
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const IGPU: &str = "ggml_vulkan: 0 = Intel(R) Arc(TM) Pro 140T GPU (16GB) (Intel Corporation) | uma: 1 | fp16: 1 | bf16: 0\n";
    const DGPU: &str = "ggml_vulkan: 1 = NVIDIA RTX PRO 2000 Blackwell Generation Laptop GPU (NVIDIA) | uma: 0 | fp16: 1 | bf16: 1\n";

    #[test]
    fn dedicated_gpu_is_the_first_one_with_its_own_memory() {
        let found = "ggml_vulkan: Found 2 Vulkan devices:\n";
        assert_eq!(dedicated_index(&format!("{found}{IGPU}{DGPU}")), Some(1));
        assert_eq!(
            dedicated_index(&format!(
                "{found}{}{IGPU}",
                DGPU.replace("vulkan: 1", "vulkan: 0")
            )),
            Some(0)
        );
        assert_eq!(dedicated_index(&format!("{found}{IGPU}")), None);
        assert_eq!(dedicated_index("usage: whisper-server [options]\n"), None);
        let name = vk_devices(DGPU).next().map(|d| d.1);
        assert_eq!(
            name,
            Some("NVIDIA RTX PRO 2000 Blackwell Generation Laptop GPU (NVIDIA)")
        );
    }

    /// The installed engine on this PC (read only): `cargo test -- --ignored gpu_of_this_pc --nocapture`.
    #[test]
    #[ignore = "needs the installed engine"]
    fn gpu_of_this_pc() {
        let exe = r"C:\Program Files\Trispr Flow Lite\engine\whisper-server.exe";
        let out = Command::new(exe).arg("--help").output().unwrap();
        let help = String::from_utf8_lossy(&out.stderr).into_owned()
            + &String::from_utf8_lossy(&out.stdout);
        println!("dedicated index: {:?}", dedicated_index(&help));
    }

    impl Engine {
        /// An engine with its launcher, probe and requester replaced.
        fn with(
            bus: Arc<EventBus>,
            log_dir: PathBuf,
            launcher: Launcher,
            probe: Probe,
            request: Requester,
        ) -> Arc<Self> {
            let mut engine = Self::new(bus, log_dir);
            let e = Arc::get_mut(&mut engine).expect("new engine");
            (e.launcher, e.probe, e.request) = (launcher, probe, request);
            engine
        }

        /// `transcribe_with` without restart counting.
        pub fn transcribe(
            self: &Arc<Self>,
            settings: &Settings,
            samples: &[f32],
            prompt: Option<&str>,
        ) -> Result<Transcript, String> {
            self.transcribe_with(settings, samples, prompt, &|| {})
        }
    }

    static LAUNCHES: AtomicUsize = AtomicUsize::new(0);

    /// A child that lives 30 s and never answers: an engine stuck in start.
    fn hanging(_: &EnginePaths, _: u16, _: &str) -> Command {
        LAUNCHES.fetch_add(1, Ordering::SeqCst);
        let mut c = Command::new("ping");
        c.args(["-n", "30", "127.0.0.1"]);
        c
    }

    fn never(_: &str, _: u16, _: u32) -> bool {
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
        let e = Engine::with(
            Arc::new(EventBus::default()),
            dir.clone(),
            Arc::new(hanging),
            never,
            Arc::new(post_inference),
        );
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
        // The answer names the model, as a dictation's does.
        {
            let mut g = e.lock();
            g.base = fake_http(r#"{"text":"x"}"#);
            g.paths = Some(EnginePaths {
                exe: PathBuf::new(),
                model: PathBuf::from("m.bin"),
            });
        }
        let t = e.transcribe_background(&s, &[0.0; 16], None).unwrap();
        assert_eq!(t.model.as_deref(), Some("m.bin"));
    }

    /// Minimal HTTP server answering every request with `body`; its base URL.
    fn fake_http(body: &'static str) -> String {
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
        format!("http://127.0.0.1:{port}/token")
    }

    #[test]
    fn health_check_rejects_a_foreign_server() {
        assert!(!is_whisper_server(&fake_http("hello from something else")));
        assert!(is_whisper_server(&fake_http(
            "<html><head><title>Whisper.cpp Server</title></head></html>"
        )));
    }

    /// Real server (build PC paths, GPU): the guessable URLs are gone; `/load`
    /// is how another program could have swapped the model.
    #[test]
    #[ignore = "needs the engine pack, a model and a GPU; run by hand"]
    fn real_server_answers_nothing_outside_its_random_path() {
        let dir = std::env::temp_dir().join(format!("tfl-real-{}", std::process::id()));
        let e = Engine::new(Arc::new(EventBus::default()), dir.clone());
        let s = Settings::default();
        let base = e.ensure_running(&s).unwrap();
        let (port, model) = (e.info(&s).port.unwrap(), e.paths(&s).model);
        let http = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(60))
            .build();
        let code = |r: Result<ureq::Response, ureq::Error>| match r {
            Ok(r) => r.status(),
            Err(ureq::Error::Status(c, _)) => c,
            Err(e) => panic!("{e}"),
        };
        let at = |p: &str| format!("http://127.0.0.1:{port}{p}");
        let load = format!(
            "--B\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{}\r\n--B--\r\n",
            model.display()
        );
        let post = |p: &str, body: &[u8]| {
            let r = http
                .post(&at(p))
                .set("Content-Type", "multipart/form-data; boundary=B")
                .send_bytes(body);
            code(r)
        };
        assert_eq!(code(http.get(&at("/")).call()), 404, "page");
        assert_eq!(code(http.get(&at("/health")).call()), 404, "health");
        assert_eq!(post("/load", load.as_bytes()), 404, "/load swaps the model");
        let wav = encode_wav(&[0.0; 1600]);
        assert_eq!(
            post("/inference", &inference_body(&wav, "en", None, 0.0, "B")),
            404
        );
        // Below the random path everything works, `/load` included.
        assert_eq!(code(http.get(&format!("{base}/")).call()), 200);
        assert!(post_inference(&base, &wav, "en", None, 0.0, Duration::from_secs(30)).is_ok());
        let url = format!("{base}/load");
        let r = http
            .post(&url)
            .set("Content-Type", "multipart/form-data; boundary=B")
            .send_bytes(load.as_bytes());
        assert_eq!(code(r), 200, "below the path /load answers");
        e.stop();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every start gets its own unguessable request path, on the command line
    /// and in the base URL that the probe and the requests use.
    #[test]
    fn each_start_gets_a_random_request_path() {
        let a = platform::random_token().unwrap();
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(a, platform::random_token().unwrap());
        let paths = EnginePaths {
            exe: "whisper-server.exe".into(),
            model: "m.bin".into(),
        };
        let args: Vec<_> = whisper_command(&paths, 8231, &a)
            .get_args()
            .map(|x| x.to_string_lossy().into_owned())
            .collect();
        let at = args.iter().position(|x| x == "--request-path").unwrap();
        assert_eq!(args[at + 1], format!("/{a}"));

        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tfl-token-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("whisper-server.exe"), b"").unwrap();
        std::fs::write(dir.join("m.bin"), b"").unwrap();
        let s = Settings {
            engine_dir: Some(dir.display().to_string()),
            model_path: Some(dir.join("m.bin").display().to_string()),
            ..Settings::default()
        };
        let tokens = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (t2, s2) = (tokens.clone(), seen.clone());
        let launcher: Launcher = Arc::new(move |_, _, token| {
            t2.lock().unwrap().push(token.to_string());
            let mut c = Command::new("ping");
            c.args(["-n", "30", "127.0.0.1"]);
            c
        });
        let requester: Requester = Arc::new(move |base, _, _, _, _, _| {
            s2.lock().unwrap().push(base.to_string());
            Ok(text(""))
        });
        let e = Engine::with(
            Arc::new(EventBus::default()),
            dir.clone(),
            launcher,
            |_, _, _| true,
            requester,
        );
        let b1 = e.ensure_running(&s).unwrap();
        e.stop();
        let b2 = e.ensure_running(&s).unwrap();
        e.stop();
        let tokens = tokens.lock().unwrap().clone();
        assert_eq!(tokens.len(), 2);
        assert_ne!(tokens[0], tokens[1], "a new path at every start");
        assert!(b1.ends_with(&format!("/{}", tokens[0])), "{b1}");
        assert!(b2.ends_with(&format!("/{}", tokens[1])), "{b2}");
        assert!(seen.lock().unwrap().contains(&b1), "the warm-up used it");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Another program binds the port while the model still loads and answers
    /// as whisper-server: it is not trusted and gets no request, not even the
    /// probe's page request (our child then exits on the failed bind).
    #[test]
    fn a_program_that_took_the_port_first_is_not_trusted() {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tfl-usurper-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("whisper-server.exe"), b"").unwrap();
        std::fs::write(dir.join("m.bin"), b"").unwrap();
        let s = Settings {
            engine_dir: Some(dir.display().to_string()),
            model_path: Some(dir.join("m.bin").display().to_string()),
            ..Settings::default()
        };
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let launcher: Launcher = Arc::new(move |_, port, _| {
            // `port` was free a moment ago; a second test run on this PC can
            // take it first (AddrInUse). Then that program is the usurper
            // and nothing listens for us: the outcome is the same.
            let l = TcpListener::bind(("127.0.0.1", port));
            let h = h.clone();
            std::thread::spawn(move || {
                for mut stream in l.iter().flat_map(TcpListener::incoming).flatten() {
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = "<title>Whisper.cpp Server</title>";
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK
Content-Length: {}
Connection: close

{body}",
                        body.len()
                    );
                }
            });
            let mut c = Command::new("ping");
            c.args(["-n", "3", "127.0.0.1"]);
            c
        });
        let requester: Requester = Arc::new(|_, _, _, _, _, _| Ok(text("hijacked")));
        let e = Engine::with(
            Arc::new(EventBus::default()),
            dir.clone(),
            launcher,
            is_our_server,
            requester,
        );
        let err = e.ensure_running(&s).unwrap_err();
        assert!(err.contains("stopped during start"), "{err}");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "the other program got a request"
        );
        assert!(!e.is_running());
        let _ = std::fs::remove_dir_all(dir);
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
        let body = inference_body(b"", "auto", Some("Trispr, Codex"), 0.0, "B");
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("name=\"prompt\"\r\n\r\nTrispr, Codex"));
        let body = inference_body(b"", "auto", Some("  "), 0.0, "B");
        assert!(!String::from_utf8_lossy(&body).contains("prompt"));
        // Fallback on (0.2 steps) from the temperature asked for; never "no fallback".
        let body = inference_body(b"", "en", None, RETRY_TEMPERATURE, "B");
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("name=\"temperature\"\r\n\r\n0.4\r\n"));
        assert!(body.contains("name=\"temperature_inc\"\r\n\r\n0.2\r\n"));
        // Never without timestamps: takes over 30 s lose words at the window border.
        assert!(body.contains("name=\"no_timestamps\"\r\n\r\nfalse\r\n"));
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
        let first = |c: [Option<PathBuf>; 2]| {
            pick(c.map(|p| p.map(|p| (p, Source::Own))), |p| p.exists()).0
        };
        assert_eq!(first([Some(gone.clone()), Some(here.clone())]), here);
        // Nothing exists: the first one, so the message names it.
        assert_eq!(first([None, Some(gone.clone())]), gone);
        assert_eq!(first([None, None]), PathBuf::new());
        let missing = |exe: &str, model: &str| {
            check_paths(&EnginePaths {
                exe: exe.into(),
                model: model.into(),
            })
            .unwrap_err()
        };
        assert!(missing("", "").starts_with("Speech engine and model not installed"));
        assert!(missing("", "m.bin").starts_with("Speech engine not installed"));
        assert!(missing("x.exe", "").starts_with("Speech model not installed"));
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

    /// Where a path comes from: the user's setting, a module's answer.
    #[test]
    fn the_source_follows_the_winner() {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        struct Answer(PathBuf);
        impl TextStages for Answer {
            fn resolve_path(&self, key: &str) -> Option<PathBuf> {
                (key == KEY_MODEL_PATH).then(|| self.0.clone())
            }
        }
        let dir = std::env::temp_dir().join(format!("tfl-src-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (installed, mine) = (dir.join("installed.bin"), dir.join("mine.bin"));
        std::fs::write(&installed, b"x").unwrap();
        std::fs::write(&mine, b"x").unwrap();
        let hooks: Arc<dyn TextStages> = Arc::new(Answer(installed.clone()));
        let (_, _, src) = resolve_sources(&Settings::default(), Some(&hooks));
        assert_eq!(src, Source::Provided);
        let s = Settings {
            model_path: Some(mine.display().to_string()),
            ..Settings::default()
        };
        assert_eq!(resolve_sources(&s, Some(&hooks)).2, Source::Own);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(not(feature = "dev-paths"))]
    #[test]
    fn without_dev_paths_a_fresh_machine_needs_setup() {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        let e = check_paths(&resolve_paths(&Settings::default())).unwrap_err();
        assert!(e.contains("not installed"), "{e}");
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

    // ------------------------------------------------ self-healing (R2)

    /// What the fake server answers, call by call (warm-up requests excluded).
    enum Answer {
        Text(&'static str),
        Fail(&'static str),
    }

    fn text(t: &str) -> Transcript {
        Transcript {
            text: t.into(),
            language: None,
            ms: 0,
            model: None,
        }
    }

    /// An engine whose child is `ping` (alive about `child_s` seconds), whose
    /// port always counts as ready, and whose requests follow `plan`
    /// (afterwards "ok"). Warm-up requests always succeed.
    struct Rig {
        engine: Arc<Engine>,
        settings: Settings,
        launches: Arc<AtomicUsize>,
        limits: Arc<Mutex<Vec<Duration>>>,
        dir: PathBuf,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.engine.stop();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Rig {
        /// A dictation request; returns the result and the restarts reported.
        fn dictate(&self) -> (Result<Transcript, String>, usize) {
            let n = AtomicUsize::new(0);
            let r = self
                .engine
                .transcribe_with(&self.settings, &[0.1; 16_000], None, &|| {
                    n.fetch_add(1, Ordering::SeqCst);
                });
            (r, n.into_inner())
        }

        fn launches(&self) -> usize {
            self.launches.load(Ordering::SeqCst)
        }
    }

    /// 1 s of silence as WAV: the warm-up request.
    fn is_warm_up(wav: &[u8]) -> bool {
        wav.len() == 44 + 2 * TARGET_RATE as usize && wav[44..].iter().all(|b| *b == 0)
    }

    fn rig(name: &str, child_s: u32, plan: Vec<Answer>) -> Option<Rig> {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return None;
        }
        let dir = std::env::temp_dir().join(format!("tfl-heal-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("whisper-server.exe"), b"").unwrap();
        std::fs::write(dir.join("m.bin"), b"").unwrap();
        let settings = Settings {
            engine_dir: Some(dir.display().to_string()),
            model_path: Some(dir.join("m.bin").display().to_string()),
            ..Settings::default()
        };
        let launches = Arc::new(AtomicUsize::new(0));
        let l2 = launches.clone();
        let launcher: Launcher = Arc::new(move |_, _, _| {
            l2.fetch_add(1, Ordering::SeqCst);
            let mut c = Command::new("ping");
            c.args(["-n", &(child_s + 1).to_string(), "127.0.0.1"]);
            c
        });
        let plan = Mutex::new(std::collections::VecDeque::from(plan));
        let limits = Arc::new(Mutex::new(Vec::new()));
        let l3 = limits.clone();
        let requester: Requester = Arc::new(move |_, wav, _, _, _, limit| {
            if is_warm_up(wav) {
                return Ok(text(""));
            }
            l3.lock().unwrap().push(limit);
            let next = plan.lock().unwrap().pop_front();
            match next.unwrap_or(Answer::Text("ok")) {
                Answer::Fail(e) => Err(e.to_string()),
                Answer::Text(t) => Ok(text(t)),
            }
        });
        let engine = Engine::with(
            Arc::new(EventBus::default()),
            dir.clone(),
            launcher,
            |_, _, _| true,
            requester,
        );
        Some(Rig {
            engine,
            settings,
            launches,
            limits,
            dir,
        })
    }

    #[test]
    fn time_limit_follows_the_audio_length() {
        assert_eq!(request_timeout(0), Duration::from_secs(15));
        assert_eq!(request_timeout(16_000 * 10), Duration::from_secs(25));
        assert_eq!(request_timeout(16_000 * 300), REQUEST_MAX, "capped");
    }

    /// (b)/(d): a server that accepts and never answers is given up after
    /// the time limit, not after the former fixed 120 s.
    #[test]
    fn a_silent_server_times_out() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let hold = std::thread::spawn(move || {
            let held: Vec<_> = l.incoming().take(1).flatten().collect();
            std::thread::sleep(Duration::from_secs(3));
            drop(held);
        });
        let t = Instant::now();
        let r = post_inference(
            &format!("http://127.0.0.1:{port}"),
            &encode_wav(&[0.0; 16]),
            "en",
            None,
            0.0,
            Duration::from_millis(400),
        );
        assert!(r.is_err());
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        hold.join().unwrap();
    }

    /// (c): HTTP error after a driver reset. The engine restarts once and
    /// the same audio is transcribed: the dictation is not lost.
    #[test]
    fn a_failed_request_restarts_once_and_keeps_the_dictation() {
        let Some(r) = rig(
            "http",
            30,
            vec![
                Answer::Fail("engine HTTP 500: ErrorDeviceLost"),
                Answer::Text("hallo"),
            ],
        ) else {
            return;
        };
        let (res, restarts) = r.dictate();
        assert_eq!(res.unwrap().text, "hallo");
        assert_eq!((restarts, r.launches()), (1, 2));
        assert!(r.engine.is_running());
        // The time limit came from the audio length: 1 s of audio.
        assert!(r
            .limits
            .lock()
            .unwrap()
            .iter()
            .all(|l| *l == Duration::from_secs(16)));
    }

    /// A changed `engine_idle_timeout_s` reaches the running engine: the
    /// watcher started with 300 s, a shorter value stops it at once.
    #[test]
    fn a_shorter_idle_timeout_reaches_the_running_engine() {
        let Some(r) = rig("idle", 30, vec![]) else {
            return;
        };
        assert_eq!(r.settings.engine_idle_timeout_s, 300);
        assert!(r.dictate().0.is_ok());
        assert!(r.engine.is_running());
        r.engine.set_idle_timeout(1);
        let until = Instant::now() + Duration::from_secs(6);
        while r.engine.is_running() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!r.engine.is_running(), "stopped under the new timeout");
    }

    /// (b) as the engine sees it: the request ran into its time limit.
    #[test]
    fn a_hanging_request_restarts_too() {
        let Some(r) = rig(
            "hang",
            30,
            vec![Answer::Fail(
                "engine request failed: timed out reading response",
            )],
        ) else {
            return;
        };
        let (res, restarts) = r.dictate();
        assert_eq!(res.unwrap().text, "ok");
        assert_eq!((restarts, r.launches()), (1, 2));
    }

    /// The restart did not help: one clear message, the engine is stopped,
    /// and the next dictation starts fresh without a restart.
    #[test]
    fn a_second_failure_gives_a_message_and_the_next_take_starts_fresh() {
        let Some(r) = rig(
            "twice",
            30,
            vec![
                Answer::Fail("engine HTTP 500"),
                Answer::Fail("engine HTTP 500"),
            ],
        ) else {
            return;
        };
        let (res, restarts) = r.dictate();
        let e = res.unwrap_err();
        assert!(e.starts_with(RESTART_FAILED), "{e}");
        assert_eq!(
            (restarts, r.launches()),
            (1, 2),
            "at most one restart per dictation"
        );
        assert!(!r.engine.is_running(), "stopped after the second failure");
        let (res, restarts) = r.dictate();
        assert_eq!(res.unwrap().text, "ok");
        assert_eq!((restarts, r.launches()), (0, 3));
    }

    /// Live preview requests fail quietly and never restart the engine.
    #[test]
    fn a_background_failure_never_restarts() {
        let Some(r) = rig("background", 30, vec![Answer::Fail("engine HTTP 500")]) else {
            return;
        };
        r.engine.ensure_running(&r.settings).unwrap();
        let res = r
            .engine
            .transcribe_background(&r.settings, &[0.1; 16_000], None);
        assert_eq!(res.unwrap_err(), "engine HTTP 500");
        assert_eq!(r.launches(), 1);
        assert!(r.engine.is_running());
        let (res, restarts) = r.dictate();
        assert_eq!(
            (res.unwrap().text.as_str(), restarts, r.launches()),
            ("ok", 0, 1)
        );
    }

    /// (a): the server ends by itself while nothing runs. Without any call
    /// it is reported as stopped (no polling: a thread waits on the exit),
    /// and the next dictation starts it again and counts the restart.
    #[test]
    fn a_dead_server_is_reported_stopped_and_restarted_on_the_next_take() {
        let Some(r) = rig("dead", 1, vec![]) else {
            return;
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        r.engine.bus.subscribe(move |e| {
            if let Event::Engine { running } = e {
                s2.lock().unwrap().push(*running);
            }
        });
        r.engine.ensure_running(&r.settings).unwrap();
        assert!(r.engine.is_running());
        let until = Instant::now() + Duration::from_secs(6);
        while r.engine.is_running() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            !r.engine.is_running(),
            "a dead server must not count as running"
        );
        assert_eq!(*seen.lock().unwrap(), vec![true, false]);
        let (res, restarts) = r.dictate();
        assert_eq!(
            (res.unwrap().text.as_str(), restarts, r.launches()),
            ("ok", 1, 2)
        );
    }

    fn host(vulkan: bool, vc_runtime: bool) -> Host {
        Host { vulkan, vc_runtime }
    }

    #[test]
    fn a_missing_library_exit_is_named_in_plain_words() {
        let code = Some(0xC000_0135u32 as i32);
        let vc = explain_exit("speech engine", code, &host(true, false)).unwrap();
        assert_eq!(
            vc,
            "The speech engine cannot start: the Microsoft Visual C++ runtime is missing."
        );
        assert!(runtime_missing(&vc) && is_plain(&vc));
        let llama = explain_exit("refinement runtime", code, &host(true, false)).unwrap();
        assert!(
            llama.starts_with("The refinement runtime cannot start"),
            "{llama}"
        );
        // The runtime is there: the missing file is one of the pack's own.
        let own = explain_exit("speech engine", code, &host(true, true)).unwrap();
        assert!(
            own.contains("Check and repair") && !runtime_missing(&own),
            "{own}"
        );
    }

    #[test]
    fn no_vulkan_loader_says_so_first_and_other_exits_stay_raw() {
        let code = Some(0xC000_0135u32 as i32);
        let m = explain_exit("speech engine", code, &host(false, false)).unwrap();
        assert_eq!(m, NO_VULKAN);
        assert!(is_plain(&m) && !runtime_missing(&m));
        for other in [Some(1), Some(0), Some(0xC000_0005u32 as i32), None] {
            assert_eq!(
                explain_exit("speech engine", other, &host(false, false)),
                None
            );
        }
        let dir = std::env::temp_dir().join(format!("tfl-vk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!vulkan_in(&dir), "no vulkan-1.dll here");
        std::fs::write(dir.join("vulkan-1.dll"), b"x").unwrap();
        assert!(vulkan_in(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_runtime_counts_as_present_system_wide_or_next_to_the_exe() {
        use std::os::windows::process::ExitStatusExt;
        let a = std::env::temp_dir().join(format!("tfl-vc-a-{}", std::process::id()));
        let b = std::env::temp_dir().join(format!("tfl-vc-b-{}", std::process::id()));
        for d in [&a, &b] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (sys, app): (&Path, &Path) = (&a, &b);
        assert!(!vc_runtime_in(&[sys, app]));
        std::fs::write(a.join("msvcp140.dll"), b"x").unwrap();
        std::fs::write(b.join("vcruntime140.dll"), b"x").unwrap();
        assert!(!vc_runtime_in(&[sys, app]), "one of three is still missing");
        std::fs::write(b.join("vcruntime140_1.dll"), b"x").unwrap();
        assert!(
            vc_runtime_in(&[sys, app]),
            "split over both folders is enough"
        );
        assert!(!vc_runtime_in(&[sys]));
        // The whole path: exit status in, plain sentence out; any other exit keeps the raw text.
        let full = "Speech engine stopped during start (x). Last log lines: ".to_string();
        let m = start_failure(
            "speech engine",
            ExitStatus::from_raw(0xC000_0135),
            Some(&a),
            full.clone(),
        );
        assert!(is_plain(&m), "{m}");
        let other = start_failure(
            "speech engine",
            ExitStatus::from_raw(1),
            Some(&a),
            full.clone(),
        );
        assert_eq!(other, full);
        for d in [&a, &b] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// The engine that ships with the app comes after the user's settings and an installed component, before the
    /// development default; without a server in it, it is not a candidate at all.
    #[test]
    fn the_shipped_engine_sits_between_the_installed_one_and_the_dev_default() {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        struct Answer(PathBuf);
        impl TextStages for Answer {
            fn resolve_path(&self, key: &str) -> Option<PathBuf> {
                (key == KEY_ENGINE_DIR).then(|| self.0.clone())
            }
        }
        let base = std::env::temp_dir().join(format!("tfl-ship-{}", std::process::id()));
        let dir = |name: &str| {
            let d = base.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("whisper-server.exe"), b"x").unwrap();
            d
        };
        let (shipped, installed, mine) = (dir("shipped"), dir("installed"), dir("mine"));
        let hooks: Arc<dyn TextStages> = Arc::new(Answer(installed.clone()));
        let own = |d: &Path| Settings {
            engine_dir: Some(d.display().to_string()),
            ..Settings::default()
        };
        let dir_of = |s: &Settings, h: Option<&Arc<dyn TextStages>>, b: &Path| {
            let (p, src, _) = sources_with(s, h, Some(b.to_path_buf()));
            (p.exe.parent().unwrap().to_path_buf(), src)
        };
        let none = Settings::default();
        assert_eq!(
            dir_of(&none, None, &shipped),
            (shipped.clone(), Source::Bundled)
        );
        assert_eq!(
            dir_of(&none, Some(&hooks), &shipped),
            (installed.clone(), Source::Provided),
            "an installed component (an update) beats the shipped one"
        );
        assert_eq!(
            dir_of(&own(&mine), Some(&hooks), &shipped),
            (mine.clone(), Source::Own)
        );
        let gone = own(&base.join("gone"));
        assert_eq!(
            dir_of(&gone, None, &shipped),
            (shipped.clone(), Source::Bundled),
            "a dead setting falls through to the shipped engine"
        );
        // A folder without the server is no candidate (`bundled_dir`): the test exe has no `engine\` next to it.
        assert_eq!(bundled_dir(), None);
        let _ = std::fs::remove_dir_all(base);
    }

    fn wait_status(e: &Engine, want: EngineStatus) -> Option<String> {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if let Some((s, m)) = e.status() {
                if s == want {
                    return m;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("status stays {:?}, not {want:?}", e.status());
    }

    /// App start and settings changes: `missing` for files that are not there, `ready` after one start, which the
    /// next check with the same paths does not repeat, `failed` for a server that does not stay up.
    #[test]
    fn readiness_is_missing_ready_or_failed() {
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tfl-ready-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("whisper-server.exe"), b"").unwrap();
        std::fs::write(dir.join("m.bin"), b"").unwrap();
        let there = Settings {
            engine_dir: Some(dir.display().to_string()),
            model_path: Some(dir.join("m.bin").display().to_string()),
            ..Settings::default()
        };
        let bus = Arc::new(EventBus::default());
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        bus.subscribe(move |e| {
            if let Event::EngineStatus { status, .. } = e {
                log.lock().unwrap().push(*status);
            }
        });
        let launches = Arc::new(AtomicUsize::new(0));
        let n = launches.clone();
        let launcher: Launcher = Arc::new(move |_, _, _| {
            n.fetch_add(1, Ordering::SeqCst);
            let mut c = Command::new("ping");
            c.args(["-n", "30", "127.0.0.1"]);
            c
        });
        let e = Engine::with(
            bus.clone(),
            dir.clone(),
            launcher,
            |_, _, _| true,
            Arc::new(|_, _, _, _, _, _| Ok(text(""))),
        );
        // Before the first check nothing is known.
        assert_eq!(e.status(), None);
        if !cfg!(feature = "dev-paths") {
            let gone = Settings {
                engine_dir: Some(dir.join("gone").display().to_string()),
                model_path: Some(dir.join("gone.bin").display().to_string()),
                ..Settings::default()
            };
            assert!(e.missing(&gone).is_some());
            e.check_ready_async(gone);
            let why = wait_status(&e, EngineStatus::Missing).unwrap();
            assert!(why.contains("not found"), "{why}");
            assert_eq!(launches.load(Ordering::SeqCst), 0, "nothing to start");
        }
        assert_eq!(e.missing(&there), None);
        e.check_ready_async(there.clone());
        assert_eq!(wait_status(&e, EngineStatus::Ready), None);
        assert!(e.is_running(), "the check started the server once");
        e.stop();
        e.check_ready_async(there.clone());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            launches.load(Ordering::SeqCst),
            1,
            "same paths: no second start"
        );
        assert!(!e.is_running());
        assert_eq!(events.lock().unwrap().last(), Some(&EngineStatus::Ready));

        // A server that ends during its start: failed, with the reason.
        let crash: Launcher = Arc::new(|_, _, _| {
            let mut c = Command::new("cmd");
            c.args(["/C", "exit", "1"]);
            c
        });
        let bad = Engine::with(
            Arc::new(EventBus::default()),
            dir.clone(),
            crash,
            never,
            Arc::new(post_inference),
        );
        bad.check_ready_async(there);
        let why = wait_status(&bad, EngineStatus::Failed).unwrap();
        assert!(why.contains("stopped during start"), "{why}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_removed_engine_file_names_the_repair() {
        let p = EnginePaths {
            exe: std::env::temp_dir()
                .join("tfl-gone")
                .join("whisper-server.exe"),
            model: PathBuf::from("m.bin"),
        };
        let e = check_paths(&p).unwrap_err();
        assert!(
            e.contains("Check and repair") && e.contains("tfl-gone"),
            "{e}"
        );
    }
}
