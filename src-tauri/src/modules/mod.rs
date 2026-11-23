//! Optional features. Each module is a Cargo feature AND has a run-time
//! `modules.<name>.enabled` setting. Core talks to modules only through
//! events, `TextStages`, `module_call` and the handles in `ModuleContext`;
//! it never names one.
//!
//! Isolation (Codex review W1): every enabled module gets its own event
//! thread with a bounded queue, so a slow `on_event` never blocks the
//! pipeline. A text stage runs at most once at a time per module, and three
//! missed deadlines in a row skip the stage for the next three dictations.
//!
//! Add a module: create `modules/<name>/mod.rs`, add the feature in
//! Cargo.toml and one `#[cfg]` line in `all()`. Remove: the reverse.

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
use crate::core::engine::Engine;
use crate::core::events::{Event, EventBus};
use crate::core::pipeline::{Pipeline, TextStages};
use crate::core::settings::SettingsStore;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Events waiting for one module before new ones are dropped.
const EVENT_QUEUE: usize = 256;
/// Missed deadlines in a row before a text stage is skipped ...
const MISS_LIMIT: u32 = 3;
/// ... for this many dictations.
const SKIP_AFTER_MISSES: u32 = 3;
/// At exit, modules get this long to handle their queued events.
const SHUTDOWN_FLUSH: Duration = Duration::from_millis(1500);

/// What a module may use. `app` is `None` in the headless self-test.
#[derive(Clone)]
#[allow(dead_code)] // `app` and `data_dir` are unused when no module is compiled in
pub struct ModuleContext {
    pub app: Option<tauri::AppHandle>,
    pub settings: Arc<SettingsStore>,
    pub bus: Arc<EventBus>,
    pub data_dir: PathBuf,
}

/// Core services. `None` in unit tests and the self-test.
#[allow(dead_code)] // used by modules from wave 3 on
impl ModuleContext {
    /// Start, stop or cancel a take; read the pipeline state.
    pub fn pipeline(&self) -> Option<Arc<Pipeline>> {
        self.bus.handles().map(|h| h.pipeline.clone())
    }

    /// `transcribe_background`, `stop`, `is_running`, `is_idle`.
    pub fn engine(&self) -> Option<Arc<Engine>> {
        self.bus.handles().map(|h| h.engine.clone())
    }

    /// `tap` for 16 kHz frames, `mic_info`.
    pub fn capture(&self) -> Option<Arc<Capture>> {
        self.bus.handles().map(|h| h.capture.clone())
    }

    /// The prompt every dictation request gets (vocabulary terms of enabled
    /// modules), so a preview request can use the same one.
    pub fn engine_prompt(&self) -> Option<String> {
        self.bus.stages().and_then(|s| s.engine_prompt())
    }

    /// First existing path an enabled module provides for `key` (see
    /// `Module::resolve_path`).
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

/// Prefix of a `transform_text` error that means "the module discarded its
/// own result" (refinement guard): the stage shows as `rejected(reason)`.
const REJECTED: &str = "rejected: ";
/// Prefix of a `transform_text` error that means "nothing to do for this
/// text": the stage shows as `skipped(reason)`.
const SKIPPED: &str = "skipped: ";

/// `transform_text` error for a result the module itself refused.
#[allow(dead_code)] // used by text stage modules
pub fn rejected(reason: &str) -> String {
    format!("{REJECTED}{reason}")
}

/// Like `rejected`, with the discarded text, so the protocol can show what
/// was refused (`StageTrace::output`; never logged).
#[allow(dead_code)] // used by text stage modules
pub fn rejected_with(reason: &str, output: &str) -> String {
    format!("{REJECTED}{reason}\n{output}")
}

/// `transform_text` error for a text the module leaves alone on purpose.
#[allow(dead_code)] // used by text stage modules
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
    /// `running`, `starting` or `stopped`: the module's `info()` item with
    /// the reserved label `INFO_STATE`. `None` when it has nothing that runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    pub items: Vec<TechItem>,
}

/// Reserved `info()` label: its value (`running`, `starting`, `stopped`) is
/// the run state of what the module runs (refinement: its llama-server);
/// `engine_info` shows it as `state` of the module, not as an item.
pub const INFO_STATE: &str = "state";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TechItem {
    pub label: String,
    pub value: String,
}

/// Reserved `info()` label: its value is the whisper.cpp version that
/// `engine_info` reports for the speech engine (the core cannot read it;
/// the updater knows it from its components).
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
    modules.retain(|m| !m.items.is_empty() || m.state.is_some());
    found
}

pub trait Module: Send + Sync {
    /// Stable name: Cargo feature, settings key, frontend folder.
    fn name(&self) -> &'static str;
    fn default_enabled(&self) -> bool;
    /// Called when the module becomes enabled (start, or switched on).
    fn init(&self, _ctx: &ModuleContext) -> Result<(), String> {
        Ok(())
    }
    /// Every event while enabled, on the module's own thread, in order.
    /// Events are dropped when 256 are waiting.
    fn on_event(&self, _ctx: &ModuleContext, _event: &Event) {}
    /// `Some(deadline)` makes this module a text stage (pipeline state Refining).
    fn text_stage(&self) -> Option<Duration> {
        None
    }
    /// Transform the cleaned text. Errors and missed deadlines keep the input.
    fn transform_text(&self, _ctx: &ModuleContext, text: &str) -> Result<String, String> {
        Ok(text.to_string())
    }
    /// Frontend entry point: `invoke("module_call", {module, method, args})`.
    fn command(&self, _ctx: &ModuleContext, method: &str, _args: Value) -> Result<Value, String> {
        Err(format!("{}: unknown method '{method}'", self.name()))
    }
    /// Called when switched off or at app exit. Free windows, children, VRAM.
    /// An `on_event` call that is already running may still finish.
    fn shutdown(&self, _ctx: &ModuleContext) {}
    /// Words for Whisper's prompt (vocabulary), asked before every transcription.
    fn engine_prompt(&self, _ctx: &ModuleContext) -> Option<String> {
        None
    }
    /// A path this module provides for `key`: the updater answers
    /// `engine_dir` and `model_path` with installed components, a module
    /// answers its own settings keys (`modules.<name>.<field>`) with what it
    /// would use, so the updater sees a component that is already there.
    /// Only existing paths. Default: none.
    fn resolve_path(&self, _ctx: &ModuleContext, _key: &str) -> Option<PathBuf> {
        None
    }
    /// Order of text stages: lower runs first; equal keeps the `all()` order.
    fn stage_order(&self) -> i32 {
        0
    }
    /// A stage that takes no noticeable time (a word replacement). It runs,
    /// but alone it does not put the pipeline into `Refining`.
    fn silent_stage(&self) -> bool {
        false
    }
    /// Entries for the tray menu, asked whenever the menu is built (start,
    /// settings change, `TrayChanged`, after a click).
    fn tray_items(&self, _ctx: &ModuleContext) -> Vec<TrayItem> {
        Vec::new()
    }
    /// Technical facts for the "Engine" section, as (label, value), read on
    /// demand (may take some ms). Default: none.
    fn info(&self, _ctx: &ModuleContext) -> Vec<(String, String)> {
        Vec::new()
    }
    /// What a text stage runs with besides its model (a preset name), for
    /// the dictation protocol. Asked after every run: must be cheap.
    fn stage_detail(&self, _ctx: &ModuleContext) -> Option<String> {
        None
    }
    /// The model a text stage uses (file name), for the dictation protocol.
    /// Asked after every run of the stage: must be cheap. Default: none.
    fn model(&self, _ctx: &ModuleContext) -> Option<String> {
        None
    }
    /// A window of its own (History). Core adds a tray entry after
    /// Settings and opens `modules/<name>/window.html`. Default: none.
    fn window(&self) -> Option<WindowSpec> {
        None
    }
    /// `update_settings`: check this module's new settings (`after`,
    /// `Value::Null` when absent) against the old ones before anything is
    /// saved, e.g. a path field with `core::paths::check_folder` /
    /// `check_file`. `Err((field, sentence))`, the field relative to the
    /// module ("server_dir"); called for every compiled module, on or off.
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
    skip_left: u32,
}

/// A module's event queue and the number of events not yet handled.
type Queue = (SyncSender<Event>, Arc<AtomicUsize>);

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
            active: Mutex::new(HashSet::new()),
            queues: Mutex::new(HashMap::new()),
            dropped: AtomicU64::new(0),
            stages: Mutex::new(HashMap::new()),
            ctx: OnceLock::new(),
            syncing: Mutex::new(()),
        })
    }

    /// Store the context, add missing `enabled` settings, start enabled modules,
    /// and forward bus events to them.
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

    fn active(&self) -> std::sync::MutexGuard<'_, HashSet<&'static str>> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn queues(&self) -> std::sync::MutexGuard<'_, HashMap<&'static str, Queue>> {
        self.queues.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_active(&self, name: &str) -> bool {
        self.active().contains(name)
    }

    /// Bring modules in line with their `enabled` settings.
    /// Call it without holding the settings write lock: `init` may write settings.
    pub fn sync(&self) {
        let Some(ctx) = self.ctx.get() else { return };
        let _one = self.syncing.lock().unwrap_or_else(|e| e.into_inner());
        let settings = ctx.settings.get();
        for m in &self.modules {
            let want = settings.module_enabled(m.name(), m.default_enabled());
            let have = self.is_active(m.name());
            if want && !have {
                match m.init(ctx) {
                    Ok(()) => {
                        self.start_events(m, ctx);
                        self.active().insert(m.name());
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
        let spawned = std::thread::Builder::new()
            .name(format!("module-{}", m.name()))
            .spawn(move || {
                while let Ok(e) = rx.recv() {
                    m2.on_event(&ctx2, &e);
                    left.fetch_sub(1, Ordering::AcqRel);
                }
            });
        match spawned {
            Ok(_) => {
                self.queues().insert(m.name(), (tx, pending));
            }
            Err(e) => log::error!("module {}: no event thread ({e}), events off", m.name()),
        }
    }

    fn stop(&self, m: &Arc<dyn Module>, ctx: &ModuleContext) {
        self.active().remove(m.name());
        self.queues().remove(m.name());
        m.shutdown(ctx);
    }

    /// Never blocks: a full queue drops the event for that module.
    fn dispatch(&self, event: &Event) {
        let queues = self.queues();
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

    /// Wait until every module handled its queued events, at most `limit`.
    /// Returns false when time ran out. Polls only while it waits.
    pub fn flush(&self, limit: Duration) -> bool {
        let until = std::time::Instant::now() + limit;
        loop {
            let busy = self
                .queues()
                .values()
                .any(|(_, n)| n.load(Ordering::Acquire) > 0);
            if !busy {
                return true;
            }
            if std::time::Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// App exit: let modules finish their queued events (History writes the
    /// last entry), then shut them down.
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

    /// The bus the registry was started with.
    pub fn bus(&self) -> Option<Arc<EventBus>> {
        self.ctx.get().map(|c| c.bus.clone())
    }

    /// Tray entries of enabled modules, with the module name for the click.
    pub fn tray_items(&self) -> Vec<(&'static str, TrayItem)> {
        let Some(ctx) = self.ctx.get() else {
            return Vec::new();
        };
        self.modules
            .iter()
            .filter(|m| self.is_active(m.name()))
            .flat_map(|m| m.tray_items(ctx).into_iter().map(|i| (m.name(), i)))
            .collect()
    }

    /// `engine_info`: the technical facts of every enabled module that has any.
    pub fn tech_info(&self) -> Vec<ModuleTech> {
        let Some(ctx) = self.ctx.get() else {
            return Vec::new();
        };
        self.modules
            .iter()
            .filter(|m| self.is_active(m.name()))
            .map(|m| {
                let mut state = None;
                let items = m
                    .info(ctx)
                    .into_iter()
                    .filter_map(|(label, value)| {
                        if label == INFO_STATE {
                            state = Some(value);
                            return None;
                        }
                        Some(TechItem { label, value })
                    })
                    .collect();
                ModuleTech {
                    module: m.name(),
                    state,
                    items,
                }
            })
            .filter(|t| !t.items.is_empty() || t.state.is_some())
            .collect()
    }

    /// `update_settings`: `Module::check_settings` of every compiled module;
    /// the field comes back as `modules.<name>.<field>`.
    pub fn check_settings(
        &self,
        before: &crate::core::settings::Settings,
        after: &crate::core::settings::Settings,
    ) -> Result<(), (String, String)> {
        for m in &self.modules {
            let get = |s: &crate::core::settings::Settings| {
                s.modules.get(m.name()).cloned().unwrap_or(Value::Null)
            };
            m.check_settings(&get(before), &get(after))
                .map_err(|(field, msg)| (format!("modules.{}.{field}", m.name()), msg))?;
        }
        Ok(())
    }

    /// Windows of enabled modules, in `all()` order.
    pub fn windows(&self) -> Vec<(&'static str, WindowSpec)> {
        self.modules
            .iter()
            .filter(|m| self.is_active(m.name()))
            .filter_map(|m| m.window().map(|w| (m.name(), w)))
            .collect()
    }

    /// Enabled text stages in run order: `stage_order`, then `all()` order.
    fn stages_in_order(&self) -> Vec<(Arc<dyn Module>, Duration)> {
        let mut v: Vec<_> = self
            .modules
            .iter()
            .filter(|m| self.is_active(m.name()))
            .filter_map(|m| m.text_stage().map(|d| (m.clone(), d)))
            .collect();
        v.sort_by_key(|(m, _)| m.stage_order());
        v
    }

    /// Decide whether a stage runs now; its "running" flag if so, else why not.
    fn stage_begin(&self, name: &'static str) -> Result<Arc<AtomicBool>, &'static str> {
        let mut stages = self.stages.lock().unwrap_or_else(|e| e.into_inner());
        let st = stages.entry(name).or_default();
        if st.skip_left > 0 {
            st.skip_left -= 1;
            log::warn!(
                "module {name}: skipped after repeated misses ({} more)",
                st.skip_left
            );
            return Err("paused after repeated timeouts");
        }
        if st.running.swap(true, Ordering::AcqRel) {
            log::warn!("module {name}: previous run still busy, skipped");
            return Err("previous run still busy");
        }
        Ok(st.running.clone())
    }

    fn stage_end(&self, name: &'static str, missed: bool) {
        let mut stages = self.stages.lock().unwrap_or_else(|e| e.into_inner());
        let st = stages.entry(name).or_default();
        if !missed {
            st.misses = 0;
            return;
        }
        st.misses += 1;
        if st.misses >= MISS_LIMIT {
            st.misses = 0;
            st.skip_left = SKIP_AFTER_MISSES;
            log::warn!("module {name}: {MISS_LIMIT} missed deadlines, skipping the next {SKIP_AFTER_MISSES}");
        }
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

    fn run(&self, text: &str) -> String {
        self.run_traced(text).0
    }

    /// Run the stages and say what each did.
    fn run_traced(&self, text: &str) -> (String, Vec<StageTrace>) {
        let mut traces = Vec::new();
        let Some(ctx) = self.ctx.get() else {
            return (text.to_string(), traces);
        };
        let mut current = text.to_string();
        for (m, deadline) in self.stages_in_order() {
            let t = std::time::Instant::now();
            let trace = |outcome, reason: Option<String>| StageTrace {
                module: m.name(),
                outcome,
                reason,
                ms: (t.elapsed().as_secs_f64() * 10_000.0).round() / 10.0,
                model: None,
                output: None,
                detail: None,
                silent: m.silent_stage(),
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
            let flag = running.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("stage-{}", m.name()))
                .spawn(move || {
                    let _ = tx.send(m2.transform_text(&ctx2, &input));
                    flag.store(false, Ordering::Release);
                });
            if let Err(e) = spawned {
                running.store(false, Ordering::Release);
                log::error!("module {}: cannot spawn the stage ({e})", m.name());
                traces.push(trace("failed", Some("no thread".into())));
                continue;
            }
            let result = rx.recv_timeout(deadline);
            self.stage_end(m.name(), result.is_err());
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
                Ok(Err(e)) => {
                    if let Some(why) = e.strip_prefix(SKIPPED) {
                        trace("skipped", Some(why.into()))
                    } else if let Some(rest) = e.strip_prefix(REJECTED) {
                        // The discarded text goes into the protocol, never the log.
                        let (why, output) = match rest.split_once('\n') {
                            Some((why, out)) => (why, Some(out.to_string())),
                            None => (rest, None),
                        };
                        log::info!("module {}: result rejected ({why}), keeping text", m.name());
                        StageTrace {
                            output,
                            ..trace("rejected", Some(why.into()))
                        }
                    } else {
                        log::warn!("module {}: {e}, keeping text", m.name());
                        trace("failed", Some(e))
                    }
                }
                Err(_) => {
                    log::warn!(
                        "module {}: missed its {} ms deadline, keeping text",
                        m.name(),
                        deadline.as_millis()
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
        self.modules
            .iter()
            .filter(|m| self.is_active(m.name()))
            .filter_map(|m| m.resolve_path(ctx, key))
            .find(|p| p.exists())
            .map(|p| crate::core::paths::normalize(&p))
    }

    fn engine_prompt(&self) -> Option<String> {
        let ctx = self.ctx.get()?;
        let parts: Vec<String> = self
            .modules
            .iter()
            .filter(|m| self.is_active(m.name()))
            .filter_map(|m| m.engine_prompt(ctx))
            .filter(|p| !p.trim().is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::Settings;
    use serde_json::json;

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
    fn repeated_misses_skip_the_stage() {
        let (r, m, _) = counted(10, 40, false);
        for _ in 0..MISS_LIMIT {
            assert_eq!(r.run("abc"), "abc");
            std::thread::sleep(Duration::from_millis(80));
        }
        let before = m.calls.load(Ordering::SeqCst);
        for _ in 0..SKIP_AFTER_MISSES {
            assert_eq!(r.run("abc"), "abc");
        }
        assert_eq!(
            m.calls.load(Ordering::SeqCst),
            before,
            "skipped without a call"
        );
        r.run("abc");
        assert_eq!(
            m.calls.load(Ordering::SeqCst),
            before + 1,
            "tried again afterwards"
        );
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
        let t = outcome(Err(rejected("translated")), 0);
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
            },
            ModuleTech {
                module: "refinement",
                state: None,
                items: vec![item("Runtime", "llama.cpp build 1")],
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
