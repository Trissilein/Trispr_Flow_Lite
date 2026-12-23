//! Optional features: a Cargo feature plus a `modules.<name>.enabled`
//! setting each. Core reaches them only through events, `TextStages`,
//! `module_call` and `ModuleContext`; it never names one. Each enabled
//! module has its own event thread with a bounded queue; a text stage runs
//! once at a time, and repeated missed deadlines pause it for a while.

#[cfg(feature = "chunking")]
pub mod chunking;
#[cfg(feature = "history")]
pub mod history;
#[cfg(feature = "live_transcript")]
pub mod live_transcript;
#[cfg(feature = "overlay")]
pub mod overlay;
#[cfg(feature = "refinement")]
pub mod refinement;
#[cfg(feature = "updater")]
pub mod updater;
#[cfg(feature = "vad")]
pub mod vad;
#[cfg(feature = "vocab")]
pub mod vocab;

use crate::core::audio::Capture;
use crate::core::engine::{Engine, Transcript};
use crate::core::events::{Event, EventBus};
use crate::core::paths::PathInUse;
use crate::core::pipeline::{Pipeline, TextStages};
use crate::core::settings::{Settings, SettingsStore};
use crate::core::{spawn, Lock};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Events waiting for one module before new ones are dropped.
const EVENT_QUEUE: usize = 256;
/// Missed deadlines without a success between them before a text stage pauses.
const MISS_LIMIT: u32 = 2;
/// How long it pauses; then one try, and a miss pauses it again (a game holds the graphics memory).
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 120_000 });
/// A failure this close to the deadline was a wait for nothing too.
const NEARLY: Duration = Duration::from_secs(1);
/// At exit, modules get this long to handle their queued events.
const SHUTDOWN_FLUSH: Duration = Duration::from_millis(1500);

/// What a module may use. `app` is `None` in the headless self-test.
#[derive(Clone)]
pub struct ModuleContext {
    pub app: Option<tauri::AppHandle>,
    pub settings: Arc<SettingsStore>,
    pub bus: Arc<EventBus>,
    pub data_dir: PathBuf,
}

/// The core services are `None` in unit tests and the plain self-test.
impl ModuleContext {
    pub fn pipeline(&self) -> Option<Arc<Pipeline>> {
        self.bus.handles().map(|h| h.pipeline.clone())
    }

    pub fn engine(&self) -> Option<Arc<Engine>> {
        self.bus.handles().map(|h| h.engine.clone())
    }

    pub fn capture(&self) -> Option<Arc<Capture>> {
        self.bus.handles().map(|h| h.capture.clone())
    }

    /// The joined prompt every dictation request gets, for preview requests.
    pub fn engine_prompt(&self) -> Option<String> {
        self.bus.stages().and_then(|s| s.engine_prompt())
    }

    /// First existing path an enabled module provides for `key`.
    pub fn resolve_path(&self, key: &str) -> Option<PathBuf> {
        self.bus.stages().and_then(|s| s.resolve_path(key))
    }

    /// The user's Documents folder (Windows Known Folder, follows OneDrive
    /// redirection); `<data>\exports` when there is none.
    pub fn documents_dir(&self) -> PathBuf {
        crate::core::platform::documents_dir()
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| self.data_dir.join("exports"))
    }
}

/// One entry a module adds to the tray menu. A click calls the module's
/// `command(method, args)`; afterwards the menu is rebuilt.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TrayItem {
    pub label: String,
    /// `Some` shows a check mark state.
    pub checked: Option<bool>,
    pub method: String,
    pub args: Value,
}

pub use crate::core::dictation::StageTrace;

/// `transform_text` error prefixes: the module discarded its own result
/// (stage `rejected`), or has nothing to do for this text (`skipped`).
const REJECTED: &str = "rejected: ";
const SKIPPED: &str = "skipped: ";

/// `transform_text` error for a result the module itself refused, with the
/// discarded text for the protocol (`StageTrace::output`; never logged).
pub fn rejected_with(reason: &str, output: &str) -> String {
    format!("{REJECTED}{reason}\n{output}")
}

/// `transform_text` error for a text the module leaves alone on purpose.
pub fn skipped(reason: &str) -> String {
    format!("{SKIPPED}{reason}")
}

/// A window a module owns: label `module-<name>`, page
/// `modules/<name>/window.html`, opened from the tray or `open_module_window`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowSpec {
    /// Window title and tray entry.
    pub title: &'static str,
    pub width: f64,
    pub height: f64,
}

/// Technical facts of one module for `engine_info`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModuleTech {
    pub module: &'static str,
    /// The `INFO_STATE` item; `None` when the module runs nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    pub items: Vec<TechItem>,
    /// The files and folders the module runs from (`Module::paths`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<PathInUse>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TechItem {
    pub label: String,
    pub value: String,
}

/// Reserved `info()` labels: the run state of what the module runs
/// (`running`, `starting`, `stopped`; shown as `ModuleTech::state`), and the
/// whisper.cpp version for `engine_info.whisper` (the updater knows it).
pub const INFO_STATE: &str = "state";
pub const WHISPER_VERSION: &str = "whisper.cpp";

/// Remove every item labelled `label` and return the first value; modules
/// left without items are dropped.
pub fn take_item(modules: &mut Vec<ModuleTech>, label: &str) -> Option<String> {
    let mut found = None;
    for m in modules.iter_mut() {
        m.items.retain(|i| {
            let hit = i.label == label;
            if hit && found.is_none() {
                found = Some(i.value.clone());
            }
            !hit
        });
    }
    modules.retain(|m| !m.items.is_empty() || m.state.is_some() || !m.paths.is_empty());
    found
}

/// One optional feature. Every method but `name` and `default_enabled` has a
/// default; docs/ARCHITECTURE.md ("Modules") describes each.
pub trait Module: Send + Sync {
    /// Cargo feature, settings key and frontend folder.
    fn name(&self) -> &'static str;
    fn default_enabled(&self) -> bool;
    fn init(&self, _ctx: &ModuleContext) -> Result<(), String> {
        Ok(())
    }
    /// On the module's own thread, in order; dropped when 256 are waiting.
    fn on_event(&self, _ctx: &ModuleContext, _event: &Event) {}
    /// `Some(deadline)` makes this module a text stage.
    fn text_stage(&self) -> Option<Duration> {
        None
    }
    /// The deadline for this input; `base` is what `text_stage` returned.
    fn stage_deadline(&self, base: Duration, _text: &str) -> Duration {
        base
    }
    /// Errors and missed deadlines keep the input text.
    fn transform_text(&self, _ctx: &ModuleContext, text: &str) -> Result<String, String> {
        Ok(text.to_string())
    }
    /// The transcript of this finished take, made while it ran; `None`: transcribe it as usual.
    /// Bounds its own waits; a panic counts as `None`.
    fn take_transcript(&self, _ctx: &ModuleContext, _samples: &[f32]) -> Option<Transcript> {
        None
    }
    /// A text stage: the text so far of a running take, to work on ahead. Returns at once.
    fn prepare(&self, _ctx: &ModuleContext, _text: &str) {}
    fn command(&self, _ctx: &ModuleContext, method: &str, _args: Value) -> Result<Value, String> {
        Err(format!("{}: unknown method '{method}'", self.name()))
    }
    /// Switched off or app exit; a running `on_event` may still finish.
    fn shutdown(&self, _ctx: &ModuleContext) {}
    /// "Free memory", only between dictations: stop what holds graphics
    /// memory; the next use starts it again.
    fn free_memory(&self, _ctx: &ModuleContext) {}
    fn engine_prompt(&self, _ctx: &ModuleContext) -> Option<String> {
        None
    }
    /// An existing path this module provides for `key` (`engine_dir`,
    /// `model_path`, or its own `modules.<name>.<field>`).
    fn resolve_path(&self, _ctx: &ModuleContext, _key: &str) -> Option<PathBuf> {
        None
    }
    fn stage_order(&self) -> i32 {
        0
    }
    /// Modules start in this order, then `all()` order. A module whose
    /// `resolve_path` others ask in `init` (the updater) is negative.
    fn init_order(&self) -> i32 {
        0
    }
    /// A quick stage: alone it does not put the pipeline into `Refining`.
    fn silent_stage(&self) -> bool {
        false
    }
    fn tray_items(&self, _ctx: &ModuleContext) -> Vec<TrayItem> {
        Vec::new()
    }
    /// (label, value) for `engine_info`, read on demand.
    fn info(&self, _ctx: &ModuleContext) -> Vec<(String, String)> {
        Vec::new()
    }
    /// The files and folders this module runs from, for the "In use" table (`engine_info`).
    fn paths(&self, _ctx: &ModuleContext) -> Vec<PathInUse> {
        Vec::new()
    }
    /// `stage_detail` and `model` are asked after every stage run: cheap.
    fn stage_detail(&self, _ctx: &ModuleContext) -> Option<String> {
        None
    }
    fn model(&self, _ctx: &ModuleContext) -> Option<String> {
        None
    }
    fn window(&self) -> Option<WindowSpec> {
        None
    }
    /// Refuse new module settings (`Value::Null` when absent) before saving:
    /// `Err((field relative to the module, sentence))`. Asked on or off.
    fn check_settings(&self, _before: &Value, _after: &Value) -> Result<(), (String, String)> {
        Ok(())
    }
}

/// Every module compiled into this build. The one place modules are listed.
#[allow(unused_mut, clippy::vec_init_then_push)]
pub fn all() -> Vec<Arc<dyn Module>> {
    let mut v: Vec<Arc<dyn Module>> = Vec::new();
    #[cfg(feature = "overlay")]
    v.push(Arc::new(overlay::Overlay));
    #[cfg(feature = "refinement")]
    v.push(Arc::new(refinement::Refinement));
    #[cfg(feature = "vad")]
    v.push(Arc::new(vad::Vad));
    #[cfg(feature = "history")]
    v.push(Arc::new(history::History));
    #[cfg(feature = "vocab")]
    v.push(Arc::new(vocab::Vocab));
    #[cfg(feature = "live_transcript")]
    v.push(Arc::new(live_transcript::LiveTranscript));
    #[cfg(feature = "chunking")]
    v.push(Arc::new(chunking::Chunking::default()));
    #[cfg(feature = "updater")]
    v.push(Arc::new(updater::Updater));
    v
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ModuleInfo {
    pub name: &'static str,
    pub enabled: bool,
}

#[derive(Default)]
struct StageState {
    running: Arc<AtomicBool>,
    misses: u32,
    paused_until: Option<Instant>,
}

/// A module's event queue and the number of events not yet handled.
type Queue = (SyncSender<Event>, Arc<AtomicUsize>);

#[derive(Default)]
pub struct Registry {
    modules: Vec<Arc<dyn Module>>,
    active: Mutex<HashSet<&'static str>>,
    queues: Mutex<HashMap<&'static str, Queue>>,
    dropped: AtomicU64,
    stages: Mutex<HashMap<&'static str, StageState>>,
    ctx: OnceLock<ModuleContext>,
    /// One `sync` at a time (two settings changes in quick succession).
    syncing: Mutex<()>,
}

impl Registry {
    pub fn new(modules: Vec<Arc<dyn Module>>) -> Arc<Self> {
        Arc::new(Self {
            modules,
            ..Default::default()
        })
    }

    /// Add missing `enabled` settings, start enabled modules, forward events.
    pub fn start(self: &Arc<Self>, ctx: ModuleContext) {
        for m in &self.modules {
            ctx.settings.ensure_module(m.name(), m.default_enabled());
        }
        let _ = ctx.settings.save();
        let bus = ctx.bus.clone();
        bus.set_stages(self.clone());
        let _ = self.ctx.set(ctx);
        let me = self.clone();
        bus.subscribe(move |e| me.dispatch(e));
        self.sync();
    }

    fn is_active(&self, name: &str) -> bool {
        self.active.locked().contains(name)
    }

    /// Enabled modules, in `all()` order.
    fn enabled(&self) -> impl Iterator<Item = &Arc<dyn Module>> {
        self.modules.iter().filter(|m| self.is_active(m.name()))
    }

    /// Bring modules in line with their `enabled` settings. Not under the
    /// settings write lock: `init` may write settings.
    pub fn sync(&self) {
        let Some(ctx) = self.ctx.get() else { return };
        let _one = self.syncing.locked();
        let settings = ctx.settings.get();
        let mut order: Vec<_> = self.modules.iter().collect();
        order.sort_by_key(|m| m.init_order());
        for m in order {
            let want = settings.module_enabled(m.name(), m.default_enabled());
            let have = self.is_active(m.name());
            if want && !have {
                match m.init(ctx) {
                    Ok(()) => {
                        self.start_events(m, ctx);
                        self.active.locked().insert(m.name());
                        log::info!("module {}: on", m.name());
                    }
                    Err(e) => ctx.bus.publish(Event::Error {
                        stage: m.name().into(),
                        message: e,
                    }),
                }
            } else if !want && have {
                self.stop(m, ctx);
                log::info!("module {}: off", m.name());
            }
        }
    }

    /// The module's event thread; it ends when its queue is dropped.
    fn start_events(&self, m: &Arc<dyn Module>, ctx: &ModuleContext) {
        let (tx, rx) = sync_channel::<Event>(EVENT_QUEUE);
        let (m2, ctx2) = (m.clone(), ctx.clone());
        let pending = Arc::new(AtomicUsize::new(0));
        let left = pending.clone();
        let spawned = spawn(&format!("module-{}", m.name()), move || {
            while let Ok(e) = rx.recv() {
                m2.on_event(&ctx2, &e);
                left.fetch_sub(1, Ordering::AcqRel);
            }
        });
        match spawned {
            Ok(()) => drop(self.queues.locked().insert(m.name(), (tx, pending))),
            Err(e) => log::error!("module {}: no event thread ({e}), events off", m.name()),
        }
    }

    fn stop(&self, m: &Arc<dyn Module>, ctx: &ModuleContext) {
        self.active.locked().remove(m.name());
        self.queues.locked().remove(m.name());
        m.shutdown(ctx);
    }

    /// Never blocks: a full queue drops the event for that module.
    fn dispatch(&self, event: &Event) {
        let queues = self.queues.locked();
        for (name, (tx, pending)) in queues.iter() {
            pending.fetch_add(1, Ordering::AcqRel);
            if let Err(e) = tx.try_send(event.clone()) {
                pending.fetch_sub(1, Ordering::AcqRel);
                if matches!(e, TrySendError::Disconnected(_)) {
                    continue;
                }
                let n = self.dropped.fetch_add(1, Ordering::Relaxed);
                if n.is_multiple_of(100) {
                    log::warn!(
                        "module {name}: event queue full, dropping events ({} so far)",
                        n + 1
                    );
                }
            }
        }
    }

    pub fn infos(&self) -> Vec<ModuleInfo> {
        self.modules
            .iter()
            .map(|m| ModuleInfo {
                name: m.name(),
                enabled: self.is_active(m.name()),
            })
            .collect()
    }

    pub fn command(&self, module: &str, method: &str, args: Value) -> Result<Value, String> {
        let ctx = self.ctx.get().ok_or("modules not started")?;
        let m = self
            .modules
            .iter()
            .find(|m| m.name() == module)
            .ok_or_else(|| format!("module '{module}' is not in this build"))?;
        if !self.is_active(module) {
            return Err(format!("module '{module}' is switched off"));
        }
        m.command(ctx, method, args)
    }

    /// Wait until every module handled its queued events; false after `limit`.
    pub fn flush(&self, limit: Duration) -> bool {
        let until = std::time::Instant::now() + limit;
        loop {
            let queues = self.queues.locked();
            if queues.values().all(|(_, n)| n.load(Ordering::Acquire) == 0) {
                return true;
            }
            drop(queues);
            if std::time::Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// App exit: queued events first (History writes the last entry).
    pub fn shutdown_all(&self) {
        let Some(ctx) = self.ctx.get() else { return };
        if !self.flush(SHUTDOWN_FLUSH) {
            log::warn!("modules: events still queued at exit, shutting down anyway");
        }
        for m in &self.modules {
            if self.is_active(m.name()) {
                self.stop(m, ctx);
            }
        }
    }

    /// `Module::free_memory` of every enabled module.
    pub fn free_memory(&self) {
        if let Some(ctx) = self.ctx.get() {
            self.enabled().for_each(|m| m.free_memory(ctx));
        }
    }

    /// The bus the registry was started with.
    pub fn bus(&self) -> Option<Arc<EventBus>> {
        self.ctx.get().map(|c| c.bus.clone())
    }

    /// Tray entries of enabled modules, with the module name for the click.
    pub fn tray_items(&self) -> Vec<(&'static str, TrayItem)> {
        let Some(ctx) = self.ctx.get() else {
            return Vec::new();
        };
        self.enabled()
            .flat_map(|m| m.tray_items(ctx).into_iter().map(|i| (m.name(), i)))
            .collect()
    }

    /// `engine_info`: the technical facts of every enabled module that has any.
    pub fn tech_info(&self) -> Vec<ModuleTech> {
        let Some(ctx) = self.ctx.get() else {
            return Vec::new();
        };
        self.enabled()
            .map(|m| {
                let (state, items): (Vec<_>, Vec<_>) =
                    m.info(ctx).into_iter().partition(|(l, _)| l == INFO_STATE);
                ModuleTech {
                    module: m.name(),
                    state: state.into_iter().next().map(|(_, v)| v),
                    items: items
                        .into_iter()
                        .map(|(label, value)| TechItem { label, value })
                        .collect(),
                    paths: m.paths(ctx),
                }
            })
            .filter(|t| !t.items.is_empty() || t.state.is_some() || !t.paths.is_empty())
            .collect()
    }

    /// `update_settings`: `Module::check_settings` of every compiled module;
    /// the field comes back as `modules.<name>.<field>`.
    pub fn check_settings(
        &self,
        before: &Settings,
        after: &Settings,
    ) -> Result<(), (String, String)> {
        for m in &self.modules {
            let get = |s: &Settings| s.modules.get(m.name()).cloned().unwrap_or(Value::Null);
            m.check_settings(&get(before), &get(after))
                .map_err(|(field, msg)| (format!("modules.{}.{field}", m.name()), msg))?;
        }
        Ok(())
    }

    /// Windows of enabled modules, in `all()` order.
    pub fn windows(&self) -> Vec<(&'static str, WindowSpec)> {
        self.enabled()
            .filter_map(|m| m.window().map(|w| (m.name(), w)))
            .collect()
    }

    /// Enabled text stages in run order: `stage_order`, then `all()` order.
    fn stages_in_order(&self) -> Vec<(Arc<dyn Module>, Duration)> {
        let mut v: Vec<_> = self
            .enabled()
            .filter_map(|m| m.text_stage().map(|d| (m.clone(), d)))
            .collect();
        v.sort_by_key(|(m, _)| m.stage_order());
        v
    }

    /// Decide whether a stage runs now; its "running" flag if so, else why not.
    fn stage_begin(&self, name: &'static str) -> Result<Arc<AtomicBool>, &'static str> {
        let mut stages = self.stages.locked();
        let st = stages.entry(name).or_default();
        if st.paused_until.is_some_and(|t| Instant::now() < t) {
            return Err("paused after repeated timeouts");
        }
        if st.running.swap(true, Ordering::AcqRel) {
            log::warn!("module {name}: previous run still busy, skipped");
            return Err("previous run still busy");
        }
        Ok(st.running.clone())
    }

    fn stage_end(&self, name: &'static str, missed: bool) {
        let mut stages = self.stages.locked();
        let st = stages.entry(name).or_default();
        if !missed {
            *st = StageState {
                running: st.running.clone(),
                ..StageState::default()
            };
            return;
        }
        st.misses += 1;
        if st.misses >= MISS_LIMIT {
            st.paused_until = Some(Instant::now() + PAUSE);
            log::warn!(
                "module {name}: {} missed deadlines, paused for {} s",
                st.misses,
                PAUSE.as_secs()
            );
        }
    }
}

/// Frees a stage's `running` flag when its thread ends, also by a panic.
struct Release(Arc<AtomicBool>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl TextStages for Registry {
    fn has_stage(&self) -> bool {
        !self.stages_in_order().is_empty()
    }

    fn visible_stage(&self) -> bool {
        self.stages_in_order()
            .iter()
            .any(|(m, _)| !m.silent_stage())
    }

    fn run_traced(&self, text: &str) -> (String, Vec<StageTrace>) {
        let mut traces = Vec::new();
        let Some(ctx) = self.ctx.get() else {
            return (text.to_string(), traces);
        };
        let mut current = text.to_string();
        for (m, base) in self.stages_in_order() {
            let deadline = m.stage_deadline(base, &current);
            let t = std::time::Instant::now();
            let trace = |outcome, reason: Option<String>| StageTrace {
                module: m.name(),
                outcome,
                reason,
                ms: (t.elapsed().as_secs_f64() * 10_000.0).round() / 10.0,
                silent: m.silent_stage(),
                ..StageTrace::default()
            };
            let running = match self.stage_begin(m.name()) {
                Ok(r) => r,
                Err(why) => {
                    traces.push(trace("skipped", Some(why.into())));
                    continue;
                }
            };
            let (tx, rx) = channel();
            let (m2, ctx2, input) = (m.clone(), ctx.clone(), current.clone());
            let flag = Release(running.clone());
            let spawned = spawn(&format!("stage-{}", m.name()), move || {
                let _flag = flag;
                let _ = tx.send(m2.transform_text(&ctx2, &input));
            });
            if let Err(e) = spawned {
                running.store(false, Ordering::Release);
                log::error!("module {}: cannot spawn the stage ({e})", m.name());
                traces.push(trace("failed", Some("no thread".into())));
                continue;
            }
            let result = rx.recv_timeout(deadline);
            let skipped = matches!(&result, Ok(Err(e)) if e.starts_with(SKIPPED));
            let failed = matches!(&result, Ok(Err(e)) if !e.starts_with(REJECTED));
            // A text it had nothing to do for says nothing about the stage.
            if !skipped {
                let late = failed && t.elapsed() + NEARLY >= deadline;
                self.stage_end(m.name(), result.is_err() || late);
            }
            let mut tr = match result {
                Ok(Ok(out)) if !out.trim().is_empty() => {
                    let changed = out != current;
                    current = out;
                    trace(if changed { "changed" } else { "unchanged" }, None)
                }
                Ok(Ok(_)) => {
                    log::warn!("module {}: empty result, keeping text", m.name());
                    trace("failed", Some("empty result".into()))
                }
                Ok(Err(e)) if e.starts_with(SKIPPED) => {
                    trace("skipped", Some(e[SKIPPED.len()..].into()))
                }
                Ok(Err(e)) if e.starts_with(REJECTED) => {
                    // The discarded text goes into the protocol, never the log.
                    let rest = &e[REJECTED.len()..];
                    let (why, output) = rest.split_once('\n').unzip();
                    let why = why.unwrap_or(rest);
                    log::info!("module {}: result rejected ({why}), keeping text", m.name());
                    StageTrace {
                        output: output.map(str::to_string),
                        ..trace("rejected", Some(why.into()))
                    }
                }
                Ok(Err(e)) => {
                    log::warn!("module {}: {e}, keeping text", m.name());
                    trace("failed", Some(e))
                }
                Err(_) => {
                    let ms = deadline.as_millis();
                    log::warn!(
                        "module {}: missed its {ms} ms deadline, keeping text",
                        m.name()
                    );
                    trace("timeout", None)
                }
            };
            if tr.outcome != "skipped" {
                tr.model = m.model(ctx);
                tr.detail = m.stage_detail(ctx);
            }
            traces.push(tr);
        }
        (current, traces)
    }

    fn resolve_path(&self, key: &str) -> Option<PathBuf> {
        let ctx = self.ctx.get()?;
        self.enabled()
            .filter_map(|m| m.resolve_path(ctx, key))
            .find(|p| p.exists())
            .map(|p| crate::core::paths::normalize(&p))
    }

    fn take_transcript(&self, samples: &[f32]) -> Option<Transcript> {
        let ctx = self.ctx.get()?;
        self.enabled().find_map(|m| {
            let asked = AssertUnwindSafe(|| m.take_transcript(ctx, samples));
            catch_unwind(asked).unwrap_or_else(|_| {
                log::error!("module {}: take_transcript panicked", m.name());
                None
            })
        })
    }

    fn prepare(&self, text_so_far: &str) {
        let Some(ctx) = self.ctx.get() else { return };
        let mut text = text_so_far.to_string();
        // Outside `stage_begin`: preparing never makes the real run "still busy" or counts a miss.
        for (m, _) in self.stages_in_order() {
            if !m.silent_stage() {
                let paused = self
                    .stages
                    .locked()
                    .get(m.name())
                    .is_some_and(|s| s.paused_until.is_some_and(|t| Instant::now() < t));
                if !paused {
                    m.prepare(ctx, &text);
                }
                return;
            }
            if let Ok(out) = m.transform_text(ctx, &text) {
                text = out;
            }
        }
    }

    fn engine_prompt(&self) -> Option<String> {
        let ctx = self.ctx.get()?;
        let parts: Vec<String> = self
            .enabled()
            .filter_map(|m| m.engine_prompt(ctx))
            .filter(|p| !p.trim().is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    impl Registry {
        pub fn run(&self, text: &str) -> String {
            self.run_traced(text).0
        }
    }

    struct Upper(Duration, u64);
    impl Module for Upper {
        fn name(&self) -> &'static str {
            "upper"
        }
        fn default_enabled(&self) -> bool {
            false
        }
        fn text_stage(&self) -> Option<Duration> {
            Some(self.0)
        }
        fn transform_text(&self, _: &ModuleContext, t: &str) -> Result<String, String> {
            std::thread::sleep(Duration::from_millis(self.1));
            Ok(t.to_uppercase())
        }
    }

    fn registry(m: Upper) -> (Arc<Registry>, Arc<SettingsStore>) {
        let settings = Arc::new(SettingsStore::in_memory(Settings::default()));
        let r = Registry::new(vec![Arc::new(m)]);
        r.start(ModuleContext {
            app: None,
            settings: settings.clone(),
            bus: Arc::new(EventBus::default()),
            data_dir: std::env::temp_dir(),
        });
        (r, settings)
    }

    fn enable(r: &Registry, s: &SettingsStore, on: bool) {
        s.update(&json!({"modules": {"upper": {"enabled": on}}}), |_| Ok(()))
            .unwrap();
        r.sync();
    }

    #[test]
    fn default_off_then_switched_on_and_off() {
        let (r, s) = registry(Upper(Duration::from_secs(1), 0));
        assert!(!r.has_stage());
        assert_eq!(r.run("abc"), "abc");
        enable(&r, &s, true);
        assert!(r.has_stage());
        assert_eq!(r.run("abc"), "ABC");
        assert_eq!(
            r.infos(),
            vec![ModuleInfo {
                name: "upper",
                enabled: true
            }]
        );
        enable(&r, &s, false);
        assert!(!r.has_stage());
        assert!(r.command("upper", "x", Value::Null).is_err());
    }

    #[test]
    fn missed_deadline_keeps_text() {
        let (r, s) = registry(Upper(Duration::from_millis(20), 300));
        enable(&r, &s, true);
        assert_eq!(r.run("abc"), "abc");
    }

    #[test]
    fn unknown_module_command() {
        let (r, _) = registry(Upper(Duration::from_secs(1), 0));
        assert!(r
            .command("nope", "x", Value::Null)
            .unwrap_err()
            .contains("not in this build"));
    }

    /// Counts transform calls; sleeps `work` ms each.
    struct Counted {
        deadline: Duration,
        work: u64,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        slow_events: bool,
        events: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Module for Counted {
        fn name(&self) -> &'static str {
            "upper"
        }
        fn default_enabled(&self) -> bool {
            true
        }
        fn text_stage(&self) -> Option<Duration> {
            Some(self.deadline)
        }
        fn transform_text(&self, _: &ModuleContext, t: &str) -> Result<String, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(self.work));
            Ok(t.to_uppercase())
        }
        fn on_event(&self, _: &ModuleContext, _: &Event) {
            if self.slow_events {
                std::thread::sleep(Duration::from_millis(500));
            }
            self.events.fetch_add(1, Ordering::SeqCst);
        }
        fn engine_prompt(&self, _: &ModuleContext) -> Option<String> {
            Some("Trispr Codex".into())
        }
    }

    fn counted(
        deadline_ms: u64,
        work: u64,
        slow_events: bool,
    ) -> (Arc<Registry>, Arc<Counted>, Arc<EventBus>) {
        let m = Arc::new(Counted {
            deadline: Duration::from_millis(deadline_ms),
            work,
            calls: Default::default(),
            slow_events,
            events: Default::default(),
        });
        let bus = Arc::new(EventBus::default());
        let r = Registry::new(vec![m.clone()]);
        r.start(ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(Settings::default())),
            bus: bus.clone(),
            data_dir: std::env::temp_dir(),
        });
        (r, m, bus)
    }

    #[test]
    fn free_memory_reaches_enabled_modules_only() {
        #[derive(Default)]
        struct Freed(AtomicUsize);
        impl Module for Freed {
            fn name(&self) -> &'static str {
                "freed"
            }
            fn default_enabled(&self) -> bool {
                true
            }
            fn free_memory(&self, _: &ModuleContext) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let m = Arc::new(Freed::default());
        let settings = Arc::new(SettingsStore::in_memory(Settings::default()));
        let r = Registry::new(vec![m.clone()]);
        r.start(ModuleContext {
            app: None,
            settings: settings.clone(),
            bus: Arc::new(EventBus::default()),
            data_dir: std::env::temp_dir(),
        });
        r.free_memory();
        assert_eq!(m.0.load(Ordering::SeqCst), 1);
        settings
            .update(&json!({"modules": {"freed": {"enabled": false}}}), |_| {
                Ok(())
            })
            .unwrap();
        r.sync();
        r.free_memory();
        assert_eq!(m.0.load(Ordering::SeqCst), 1, "switched off: not asked");
    }

    #[test]
    fn slow_on_event_never_blocks_publish() {
        let (_r, m, bus) = counted(1000, 0, true);
        let t = std::time::Instant::now();
        for _ in 0..3 {
            bus.publish(Event::SettingsChanged);
        }
        assert!(
            t.elapsed() < Duration::from_millis(100),
            "{:?}",
            t.elapsed()
        );
        std::thread::sleep(Duration::from_millis(1700));
        assert_eq!(
            m.events.load(Ordering::SeqCst),
            3,
            "events arrive in order, later"
        );
    }

    #[test]
    fn one_stage_run_at_a_time() {
        let (r, m, _) = counted(20, 300, false);
        assert_eq!(r.run("abc"), "abc");
        // The first run still works on it: the second does not start another.
        assert_eq!(r.run("abc"), "abc");
        assert_eq!(m.calls.load(Ordering::SeqCst), 1);
        std::thread::sleep(Duration::from_millis(400));
        r.run("abc");
        assert_eq!(m.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn repeated_misses_pause_the_stage_and_one_more_miss_pauses_it_again() {
        let (r, m, _) = counted(10, 40, false);
        let miss = || {
            assert_eq!(r.run("abc"), "abc");
            std::thread::sleep(Duration::from_millis(80));
        };
        let calls = || m.calls.load(Ordering::SeqCst);
        for _ in 0..MISS_LIMIT {
            miss();
        }
        let before = calls();
        assert_eq!(r.run("abc"), "abc");
        assert_eq!(calls(), before, "paused: no call");
        std::thread::sleep(PAUSE);
        miss();
        assert_eq!(calls(), before + 1, "one try after the pause");
        r.run("abc");
        assert_eq!(calls(), before + 1, "that try missed too: paused at once");
    }

    /// The owner's log: 18 misses, never three in a row, because short dictations came between them.
    #[test]
    fn a_skipped_text_does_not_reset_the_misses_and_a_late_failure_counts() {
        struct Slow;
        impl Module for Slow {
            fn name(&self) -> &'static str {
                "refinement"
            }
            fn default_enabled(&self) -> bool {
                true
            }
            fn text_stage(&self) -> Option<Duration> {
                Some(Duration::from_millis(500))
            }
            fn transform_text(&self, _: &ModuleContext, text: &str) -> Result<String, String> {
                match text {
                    "short" => Err(skipped("text too short to refine")),
                    "ok" => Ok("fine".into()),
                    _ => Err("model did not answer in time".into()),
                }
            }
        }
        let r = tagged(vec![Arc::new(Slow)]);
        let reason = |text: &str| {
            std::thread::sleep(Duration::from_millis(20)); // the last run's thread ends
            r.run_traced(text).1[0].reason.clone()
        };
        let paused = Some("paused after repeated timeouts".to_string());
        for text in ["long", "ok", "long", "short"] {
            assert_ne!(
                reason(text),
                paused,
                "a success between two misses resets them"
            );
        }
        assert_ne!(reason("long"), paused);
        assert_eq!(reason("long"), paused, "the short text did not");
    }

    #[test]
    fn engine_prompt_comes_from_enabled_modules() {
        let (r, _, _) = counted(1000, 0, false);
        assert_eq!(r.engine_prompt().as_deref(), Some("Trispr Codex"));
        r.shutdown_all();
        assert_eq!(r.engine_prompt(), None);
    }

    /// A stage with a fixed order and kind that appends its tag.
    struct Tag(&'static str, i32, bool);
    impl Module for Tag {
        fn name(&self) -> &'static str {
            self.0
        }
        fn default_enabled(&self) -> bool {
            true
        }
        fn text_stage(&self) -> Option<Duration> {
            Some(Duration::from_secs(1))
        }
        fn stage_order(&self) -> i32 {
            self.1
        }
        fn silent_stage(&self) -> bool {
            self.2
        }
        fn transform_text(&self, _: &ModuleContext, t: &str) -> Result<String, String> {
            Ok(format!("{t}>{}", self.0))
        }
        fn tray_items(&self, _: &ModuleContext) -> Vec<TrayItem> {
            vec![TrayItem {
                label: format!("{} item", self.0),
                checked: Some(self.2),
                method: "x".into(),
                args: Value::Null,
            }]
        }
    }

    fn tagged(mods: Vec<Arc<dyn Module>>) -> Arc<Registry> {
        let r = Registry::new(mods);
        r.start(ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(Settings::default())),
            bus: Arc::new(EventBus::default()),
            data_dir: std::env::temp_dir(),
        });
        r
    }

    struct Panics(Arc<std::sync::atomic::AtomicUsize>);
    impl Module for Panics {
        fn name(&self) -> &'static str {
            "panics"
        }
        fn default_enabled(&self) -> bool {
            true
        }
        fn text_stage(&self) -> Option<Duration> {
            Some(Duration::from_secs(2))
        }
        fn transform_text(&self, _: &ModuleContext, t: &str) -> Result<String, String> {
            if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("stage bug");
            }
            Ok(t.to_uppercase())
        }
    }

    #[test]
    fn a_panicking_stage_does_not_block_the_next_dictation() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = tagged(vec![Arc::new(Panics(calls.clone()))]);
        let (out, _) = r.run_traced("one");
        assert_eq!(out, "one", "the panic keeps the text");
        // The flag must be free again; without a guard it says "still busy".
        std::thread::sleep(Duration::from_millis(50));
        let (out, traces) = r.run_traced("two");
        assert_eq!(traces[0].outcome, "changed", "{traces:?}");
        assert_eq!(out, "TWO");
    }

    #[test]
    fn stage_order_beats_list_position() {
        // Listed refinement first, vocab second: vocab still runs first.
        let r = tagged(vec![
            Arc::new(Tag("refinement", 0, false)),
            Arc::new(Tag("vocab", -10, true)),
        ]);
        let (out, traces) = r.run_traced("t");
        assert_eq!(out, "t>vocab>refinement");
        let names: Vec<_> = traces.iter().map(|t| (t.module, t.outcome)).collect();
        assert_eq!(names, vec![("vocab", "changed"), ("refinement", "changed")]);
    }

    #[test]
    fn silent_stage_alone_is_not_visible() {
        let r = tagged(vec![Arc::new(Tag("vocab", -10, true))]);
        assert!(r.has_stage());
        assert!(!r.visible_stage());
        let r = tagged(vec![
            Arc::new(Tag("vocab", -10, true)),
            Arc::new(Tag("refinement", 0, false)),
        ]);
        assert!(r.visible_stage());
    }

    #[test]
    fn tray_items_come_from_enabled_modules() {
        let r = tagged(vec![Arc::new(Tag("vad", 0, true))]);
        let items = r.tray_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0, "vad");
        r.shutdown_all();
        assert!(r.tray_items().is_empty());
    }

    #[test]
    fn context_offers_the_joined_engine_prompt() {
        let (r, _, bus) = counted(1000, 0, false);
        let ctx = ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(Settings::default())),
            bus,
            data_dir: std::env::temp_dir(),
        };
        assert_eq!(ctx.engine_prompt().as_deref(), Some("Trispr Codex"));
        r.shutdown_all();
        assert_eq!(ctx.engine_prompt(), None);
    }

    struct Provides(&'static str, PathBuf);
    impl Module for Provides {
        fn name(&self) -> &'static str {
            self.0
        }
        fn default_enabled(&self) -> bool {
            true
        }
        fn resolve_path(&self, _: &ModuleContext, key: &str) -> Option<PathBuf> {
            (key == "model_path").then(|| self.1.clone())
        }
    }

    #[test]
    fn resolve_path_takes_the_first_existing_answer() {
        let here = std::env::temp_dir();
        let r = tagged(vec![
            Arc::new(Provides("a", PathBuf::from(r"Z:\gone"))),
            Arc::new(Provides("b", here.clone())),
        ]);
        assert_eq!(r.resolve_path("model_path"), Some(here));
        assert_eq!(r.resolve_path("engine_dir"), None);
        r.shutdown_all();
        assert_eq!(
            r.resolve_path("model_path"),
            None,
            "only enabled modules answer"
        );
    }

    /// A module that asks `resolve_path` in `init` (refinement looks for its
    /// runtime) sees what a provider answers only when the provider is on
    /// first, whatever the list order: the installed runtime must be found at
    /// start in a build without `dev-paths`.
    #[test]
    fn a_path_provider_starts_before_the_modules_that_ask() {
        struct Asks(Arc<Mutex<Option<bool>>>);
        impl Module for Asks {
            fn name(&self) -> &'static str {
                "asks"
            }
            fn default_enabled(&self) -> bool {
                true
            }
            fn init(&self, ctx: &ModuleContext) -> Result<(), String> {
                *self.0.locked() = Some(ctx.resolve_path("model_path").is_some());
                Ok(())
            }
        }
        struct First(PathBuf);
        impl Module for First {
            fn name(&self) -> &'static str {
                "first"
            }
            fn default_enabled(&self) -> bool {
                true
            }
            fn init_order(&self) -> i32 {
                -10
            }
            fn resolve_path(&self, _: &ModuleContext, key: &str) -> Option<PathBuf> {
                (key == "model_path").then(|| self.0.clone())
            }
        }
        let seen = Arc::new(Mutex::new(None));
        let r = tagged(vec![
            Arc::new(Asks(seen.clone())),
            Arc::new(First(std::env::temp_dir())),
        ]);
        assert_eq!(
            *seen.locked(),
            Some(true),
            "asked before the provider was on"
        );
        let names: Vec<_> = r.infos().iter().map(|i| i.name).collect();
        assert_eq!(names, ["asks", "first"], "the list order is unchanged");
    }

    #[test]
    fn flush_waits_for_queued_events() {
        let (r, m, bus) = counted(1000, 0, true);
        bus.publish(Event::SettingsChanged);
        bus.publish(Event::SettingsChanged);
        assert!(!r.flush(Duration::from_millis(100)), "still working");
        assert!(r.flush(Duration::from_secs(3)));
        assert_eq!(m.events.load(Ordering::SeqCst), 2);
        // Exit flushes before shutdown.
        bus.publish(Event::SettingsChanged);
        r.shutdown_all();
        assert_eq!(m.events.load(Ordering::SeqCst), 3);
    }

    /// A stage that answers what it is told; `info` names a model.
    struct Says(&'static str, Result<&'static str, String>, u64);
    impl Module for Says {
        fn name(&self) -> &'static str {
            self.0
        }
        fn default_enabled(&self) -> bool {
            true
        }
        fn text_stage(&self) -> Option<Duration> {
            Some(Duration::from_millis(200))
        }
        fn transform_text(&self, _: &ModuleContext, t: &str) -> Result<String, String> {
            std::thread::sleep(Duration::from_millis(self.2));
            match &self.1 {
                Ok("same") => Ok(t.to_string()),
                Ok(s) => Ok(s.to_string()),
                Err(e) => Err(e.clone()),
            }
        }
        fn info(&self, _: &ModuleContext) -> Vec<(String, String)> {
            vec![("Runtime".into(), "llama.cpp build 1".into())]
        }
        fn model(&self, _: &ModuleContext) -> Option<String> {
            Some("m.gguf".into())
        }
        fn stage_detail(&self, _: &ModuleContext) -> Option<String> {
            Some("Minimal (clean)".into())
        }
        fn window(&self) -> Option<WindowSpec> {
            (self.0 == "a").then_some(WindowSpec {
                title: "A",
                width: 600.0,
                height: 400.0,
            })
        }
    }

    fn outcome(answer: Result<&'static str, String>, work: u64) -> StageTrace {
        let r = tagged(vec![Arc::new(Says("a", answer, work))]);
        let (_, mut t) = r.run_traced("text");
        assert_eq!(t.len(), 1);
        t.remove(0)
    }

    #[test]
    fn stage_outcomes_for_the_protocol() {
        let t = outcome(Ok("other"), 0);
        assert_eq!((t.outcome, t.reason.as_deref()), ("changed", None));
        assert_eq!(t.model.as_deref(), Some("m.gguf"));
        assert_eq!(t.detail.as_deref(), Some("Minimal (clean)"));
        assert_eq!(outcome(Ok("same"), 0).outcome, "unchanged");
        let t = outcome(Err(format!("{REJECTED}translated")), 0);
        assert_eq!(
            (t.outcome, t.reason.as_deref()),
            ("rejected", Some("translated"))
        );
        assert_eq!(t.output, None);
        let t = outcome(Err(rejected_with("translated", "Hello\nthere")), 0);
        assert_eq!(t.reason.as_deref(), Some("translated"));
        assert_eq!(
            t.output.as_deref(),
            Some("Hello\nthere"),
            "the discarded text, whole"
        );
        let t = outcome(Err(skipped("text too short")), 0);
        assert_eq!(
            (t.outcome, t.reason.as_deref()),
            ("skipped", Some("text too short"))
        );
        assert_eq!(t.model, None, "a skipped stage names no model");
        let t = outcome(Err("server gone".into()), 0);
        assert_eq!(
            (t.outcome, t.reason.as_deref()),
            ("failed", Some("server gone"))
        );
        let t = outcome(Ok(" "), 0);
        assert_eq!(
            (t.outcome, t.reason.as_deref()),
            ("failed", Some("empty result"))
        );
        let t = outcome(Ok("late"), 400);
        assert_eq!((t.outcome, t.reason.as_deref()), ("timeout", None));
        assert!(t.ms >= 190.0, "{}", t.ms);
    }

    #[test]
    fn busy_and_paused_stages_are_skipped_with_a_reason() {
        let (r, _, _) = counted(20, 300, false);
        assert_eq!(r.run_traced("abc").1[0].outcome, "timeout");
        let t = &r.run_traced("abc").1[0];
        assert_eq!(
            (t.outcome, t.reason.as_deref()),
            ("skipped", Some("previous run still busy"))
        );
    }

    /// A module that writes its own settings in `init` (refinement migrates
    /// an old custom prompt): fine while no one holds the write lock, which
    /// `update_settings` now releases before `sync`. Concurrent syncs start
    /// a module once.
    #[test]
    fn init_may_write_settings_and_syncs_do_not_overlap() {
        struct Writes(Arc<AtomicUsize>);
        impl Module for Writes {
            fn name(&self) -> &'static str {
                "writes"
            }
            fn default_enabled(&self) -> bool {
                false
            }
            fn init(&self, ctx: &ModuleContext) -> Result<(), String> {
                self.0.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(50));
                ctx.settings
                    .update(&json!({"modules": {"writes": {"migrated": true}}}), |_| {
                        Ok(())
                    })
                    .map(|_| ())
            }
        }
        let inits = Arc::new(AtomicUsize::new(0));
        let settings = Arc::new(SettingsStore::in_memory(Settings::default()));
        let r = Registry::new(vec![Arc::new(Writes(inits.clone()))]);
        r.start(ModuleContext {
            app: None,
            settings: settings.clone(),
            bus: Arc::new(EventBus::default()),
            data_dir: std::env::temp_dir(),
        });
        settings
            .update(&json!({"modules": {"writes": {"enabled": true}}}), |_| {
                Ok(())
            })
            .unwrap();
        let (r1, r2) = (r.clone(), r.clone());
        let a = std::thread::spawn(move || r1.sync());
        let b = std::thread::spawn(move || r2.sync());
        a.join().unwrap();
        b.join().unwrap();
        assert_eq!(inits.load(Ordering::SeqCst), 1);
        assert_eq!(settings.get().modules["writes"]["migrated"], true);
    }

    /// A module that runs something reports its state through the reserved
    /// label, and checks its path setting before anything is saved.
    struct Runs;
    impl Module for Runs {
        fn name(&self) -> &'static str {
            "runs"
        }
        fn default_enabled(&self) -> bool {
            true
        }
        fn info(&self, _: &ModuleContext) -> Vec<(String, String)> {
            vec![
                (INFO_STATE.into(), "starting".into()),
                ("Model".into(), "m.gguf".into()),
            ]
        }
        fn check_settings(&self, before: &Value, after: &Value) -> Result<(), (String, String)> {
            let dir = after.get("dir").and_then(Value::as_str);
            if dir != before.get("dir").and_then(Value::as_str) {
                if let Some(d) = dir {
                    crate::core::paths::check_folder(d, None).map_err(|m| ("dir".into(), m))?;
                }
            }
            Ok(())
        }
    }

    #[test]
    fn module_state_and_settings_check() {
        let r = tagged(vec![Arc::new(Runs)]);
        let info = r.tech_info();
        assert_eq!(info[0].state.as_deref(), Some("starting"));
        assert_eq!(info[0].items.len(), 1, "the state is not an item");
        let before = Settings::default();
        let mut after = Settings::default();
        after
            .modules
            .insert("runs".into(), json!({"enabled": true, "dir": r"Z:\gone"}));
        let (field, msg) = r.check_settings(&before, &after).unwrap_err();
        assert_eq!(field, "modules.runs.dir");
        assert_eq!(msg, "This folder does not exist.");
        after.modules.insert(
            "runs".into(),
            json!({"dir": std::env::temp_dir().display().to_string()}),
        );
        r.check_settings(&before, &after).unwrap();
    }

    #[test]
    fn reserved_label_is_taken_out() {
        let item = |l: &str, v: &str| TechItem {
            label: l.into(),
            value: v.into(),
        };
        let mut m = vec![
            ModuleTech {
                module: "updater",
                state: None,
                items: vec![item(WHISPER_VERSION, "1.9.5")],
                paths: vec![],
            },
            ModuleTech {
                module: "refinement",
                state: None,
                items: vec![item("Runtime", "llama.cpp build 1")],
                paths: vec![],
            },
        ];
        assert_eq!(take_item(&mut m, WHISPER_VERSION).as_deref(), Some("1.9.5"));
        assert_eq!(m.len(), 1, "the updater had nothing else");
        assert_eq!(take_item(&mut m, WHISPER_VERSION), None);
    }

    #[test]
    fn tech_info_and_windows_of_enabled_modules() {
        let r = tagged(vec![
            Arc::new(Says("a", Ok("x"), 0)),
            Arc::new(Tag("b", 0, false)),
        ]);
        let info = r.tech_info();
        assert_eq!(info.len(), 1, "modules without facts are left out");
        assert_eq!(info[0].module, "a");
        assert_eq!(info[0].items[0].label, "Runtime");
        let w = r.windows();
        assert_eq!(w.len(), 1);
        assert_eq!((w[0].0, w[0].1.title), ("a", "A"));
        r.shutdown_all();
        assert!(r.windows().is_empty() && r.tech_info().is_empty());
    }

    /// Prepares and transcribes ahead; panics when asked for a transcript if told to.
    struct Ahead(&'static str, bool, Arc<Mutex<Vec<String>>>);
    impl Module for Ahead {
        fn name(&self) -> &'static str {
            self.0
        }
        fn default_enabled(&self) -> bool {
            true
        }
        fn text_stage(&self) -> Option<Duration> {
            Some(Duration::from_secs(1))
        }
        fn prepare(&self, _: &ModuleContext, text: &str) {
            self.2.locked().push(text.into());
        }
        fn take_transcript(&self, _: &ModuleContext, samples: &[f32]) -> Option<Transcript> {
            assert!(!self.1, "module bug");
            (!samples.is_empty()).then(|| Transcript {
                text: self.0.into(),
                language: None,
                ms: 1,
                model: None,
            })
        }
    }

    #[test]
    fn prepare_runs_the_silent_stages_first_and_a_panic_gives_no_transcript() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let r = tagged(vec![
            Arc::new(Ahead("refinement", false, seen.clone())),
            Arc::new(Tag("vocab", -10, true)),
        ]);
        r.prepare("so far");
        assert_eq!(*seen.locked(), ["so far>vocab"]);
        assert_eq!(r.take_transcript(&[0.0]).unwrap().text, "refinement");
        assert_eq!(r.take_transcript(&[]), None);
        let r = tagged(vec![Arc::new(Ahead("broken", true, seen))]);
        assert_eq!(r.take_transcript(&[0.0]), None);
    }

    #[test]
    fn compiled_modules_have_unique_names() {
        let names: Vec<_> = all().iter().map(|m| m.name()).collect();
        let set: HashSet<_> = names.iter().collect();
        assert_eq!(names.len(), set.len());
        #[cfg(feature = "overlay")]
        assert!(names.contains(&"overlay"));
        #[cfg(not(feature = "refinement"))]
        assert!(!names.contains(&"refinement"));
    }
}
