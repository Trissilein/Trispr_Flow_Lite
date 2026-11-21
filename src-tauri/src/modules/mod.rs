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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Events waiting for one module before new ones are dropped.
const EVENT_QUEUE: usize = 256;
/// Missed deadlines in a row before a text stage is skipped ...
const MISS_LIMIT: u32 = 3;
/// ... for this many dictations.
const SKIP_AFTER_MISSES: u32 = 3;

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

pub struct Registry {
    modules: Vec<Arc<dyn Module>>,
    active: Mutex<HashSet<&'static str>>,
    queues: Mutex<HashMap<&'static str, SyncSender<Event>>>,
    dropped: AtomicU64,
    stages: Mutex<HashMap<&'static str, StageState>>,
    ctx: OnceLock<ModuleContext>,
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
        let _ = self.ctx.set(ctx);
        let me = self.clone();
        bus.subscribe(move |e| me.dispatch(e));
        self.sync();
    }

    fn active(&self) -> std::sync::MutexGuard<'_, HashSet<&'static str>> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn queues(&self) -> std::sync::MutexGuard<'_, HashMap<&'static str, SyncSender<Event>>> {
        self.queues.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_active(&self, name: &str) -> bool {
        self.active().contains(name)
    }

    /// Bring modules in line with their `enabled` settings.
    pub fn sync(&self) {
        let Some(ctx) = self.ctx.get() else { return };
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
        let spawned = std::thread::Builder::new()
            .name(format!("module-{}", m.name()))
            .spawn(move || {
                while let Ok(e) = rx.recv() {
                    m2.on_event(&ctx2, &e);
                }
            });
        match spawned {
            Ok(_) => {
                self.queues().insert(m.name(), tx);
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
        for (name, tx) in queues.iter() {
            if let Err(TrySendError::Full(_)) = tx.try_send(event.clone()) {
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

    pub fn shutdown_all(&self) {
        let Some(ctx) = self.ctx.get() else { return };
        for m in &self.modules {
            if self.is_active(m.name()) {
                self.stop(m, ctx);
            }
        }
    }

    /// Decide whether a stage runs now; returns its "running" flag if so.
    fn stage_begin(&self, name: &'static str) -> Option<Arc<AtomicBool>> {
        let mut stages = self.stages.lock().unwrap_or_else(|e| e.into_inner());
        let st = stages.entry(name).or_default();
        if st.skip_left > 0 {
            st.skip_left -= 1;
            log::warn!(
                "module {name}: skipped after repeated misses ({} more)",
                st.skip_left
            );
            return None;
        }
        if st.running.swap(true, Ordering::AcqRel) {
            log::warn!("module {name}: previous run still busy, skipped");
            return None;
        }
        Some(st.running.clone())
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
        self.modules
            .iter()
            .any(|m| m.text_stage().is_some() && self.is_active(m.name()))
    }

    fn run(&self, text: &str) -> String {
        let Some(ctx) = self.ctx.get() else {
            return text.to_string();
        };
        let mut current = text.to_string();
        for m in &self.modules {
            let Some(deadline) = m.text_stage() else {
                continue;
            };
            if !self.is_active(m.name()) {
                continue;
            }
            let Some(running) = self.stage_begin(m.name()) else {
                continue;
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
                continue;
            }
            let result = rx.recv_timeout(deadline);
            self.stage_end(m.name(), result.is_err());
            match result {
                Ok(Ok(out)) if !out.trim().is_empty() => current = out,
                Ok(Ok(_)) => log::warn!("module {}: empty result, keeping text", m.name()),
                Ok(Err(e)) => log::warn!("module {}: {e}, keeping text", m.name()),
                Err(_) => log::warn!(
                    "module {}: missed its {} ms deadline, keeping text",
                    m.name(),
                    deadline.as_millis()
                ),
            }
        }
        current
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
