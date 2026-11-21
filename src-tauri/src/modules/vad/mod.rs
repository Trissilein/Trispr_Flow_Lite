//! Hands-free mode: starts a take when you speak and ends it after a pause.
//! Default OFF, one user setting (`sensitivity`, 1 to 5).
//!
//! The module listens to the capture tap (16 kHz frames), runs the detector
//! (`detect`, rules in `control`) and calls `start_take` / `stop_take` on the
//! pipeline. The take is an ordinary one: the ring-buffer pre-roll puts the
//! start of the sentence into it, the grace time keeps the end, cleanup and
//! paste work as for the hotkeys. It needs the microphone mode "always open":
//! in mode B no frames flow between takes, so nothing could be heard.
//!
//! No timers: the worker thread blocks on the tap. It exists only while the
//! module is on AND the mode is "always open" (`sync_worker`): a worker in
//! mode B could not be woken (a blocked `recv` sees the stop flag only with
//! the next frame) and would pile up with every on/off. With the module off
//! the thread is gone and the audio callback does no extra work. Core wish:
//! a tap handle with `close()`, so that even a worker that was running when
//! the mode switched could be woken at once.
//!
//! `module_call` methods: `status`, `pause` (`{ on: bool }`, not persisted).

mod control;
mod detect;
#[cfg(test)]
mod scenarios;

use super::{Module, ModuleContext, TrayItem};
use crate::core::events::Event;
use crate::core::pipeline::{Pipeline, PipelineState};
use crate::core::settings::{MicMode, Settings};
use control::{Act, Controller, Env};
use detect::Tuning;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

const NAME: &str = "vad";

/// No new take for this long after a paste: the paste itself (Ctrl+V, the
/// target app's reaction) must never be taken for speech.
const LOCKOUT_MS: u64 = 600;
/// Pre-roll the detector needs so that no first word is lost: the ring holds
/// what was said before `start_take`. Measured in `scenarios` (sim with the
/// core's `Recorder`): first sound to `start_take` is 120 ms for a clear
/// start, 180 ms for a 600 ms fade-in, 370 to 390 ms when the first syllable is
/// soft and noise of -50 to -35 dBFS sits under it, 740 ms at sensitivity 1
/// with -30 dBFS noise (the worst case measured). The ring must hold that plus
/// the hand-over to the pipeline (milliseconds); 1000 ms keeps 260 ms of margin
/// over the worst case. The default pre-roll is 1500 ms.
pub const NEEDED_PREROLL_MS: u32 = 1000;
/// No frames for this long while the mic mode is right: the microphone is not delivering.
const NO_AUDIO_MS: u64 = 1500;
/// Frames the tap may hold for the worker (about 640 ms).
const TAP_FRAMES: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    /// 1 (only clear speech) to 5 (soft speech, easier to false-trigger).
    sensitivity: u8,
}

impl Default for Config {
    fn default() -> Self {
        Self { sensitivity: 3 }
    }
}

/// Worker threads that exist (one per live tap); the test counts them.
static WORKERS: AtomicUsize = AtomicUsize::new(0);

/// Counts a worker thread for as long as it lives.
struct Live;

impl Live {
    fn new() -> Self {
        WORKERS.fetch_add(1, Ordering::SeqCst);
        Live
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What the worker thread and the commands share.
struct Shared {
    epoch: Instant,
    sensitivity: AtomicU8,
    grace_ms: AtomicU32,
    mode_a: AtomicBool,
    paused: AtomicBool,
    /// Pre-roll setting, for the status only.
    preroll_ms: AtomicU32,
    lock_until_ms: AtomicU64,
    last_frame_ms: AtomicU64,
    hearing: AtomicBool,
    level_db: AtomicU32,
    floor_db: AtomicU32,
    threshold_db: AtomicU32,
    /// Error for the wrong mic mode was published (once per switch).
    warned: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            sensitivity: AtomicU8::new(3),
            grace_ms: AtomicU32::new(300),
            mode_a: AtomicBool::new(true),
            paused: AtomicBool::new(false),
            preroll_ms: AtomicU32::new(1500),
            lock_until_ms: AtomicU64::new(0),
            last_frame_ms: AtomicU64::new(0),
            hearing: AtomicBool::new(false),
            level_db: AtomicU32::new(0),
            floor_db: AtomicU32::new(0),
            threshold_db: AtomicU32::new(0),
            warned: AtomicBool::new(false),
        }
    }

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    fn tuning(&self) -> Tuning {
        Tuning::new(
            self.sensitivity.load(Ordering::Relaxed),
            self.grace_ms.load(Ordering::Relaxed),
        )
    }

    fn refresh(&self, s: &Settings) {
        let cfg: Config = s.module_config(NAME);
        self.sensitivity
            .store(cfg.sensitivity.clamp(1, 5), Ordering::Relaxed);
        self.grace_ms.store(s.grace_ms, Ordering::Relaxed);
        self.preroll_ms.store(s.preroll_ms, Ordering::Relaxed);
        self.mode_a
            .store(s.mic_mode == MicMode::AlwaysOpen, Ordering::Relaxed);
    }

    fn put(slot: &AtomicU32, v: f32) {
        slot.store(v.to_bits(), Ordering::Relaxed);
    }

    fn get(slot: &AtomicU32) -> f32 {
        f32::from_bits(slot.load(Ordering::Relaxed))
    }
}

struct State {
    shared: Arc<Shared>,
    /// Stop flag of the running worker, if any.
    worker: Mutex<Option<Arc<AtomicBool>>>,
}

fn state() -> &'static State {
    static S: OnceLock<State> = OnceLock::new();
    S.get_or_init(|| State {
        shared: Arc::new(Shared::new()),
        worker: Mutex::new(None),
    })
}

/// The pipeline as the worker sees it; a fake in tests.
trait Host: Send + 'static {
    fn state(&self) -> PipelineState;
    fn start(&self);
    fn stop(&self);
    fn cancel(&self);
}

impl Host for Arc<Pipeline> {
    fn state(&self) -> PipelineState {
        Pipeline::state(self)
    }
    fn start(&self) {
        self.start_take();
    }
    fn stop(&self) {
        self.stop_take();
    }
    fn cancel(&self) {
        self.cancel_take();
    }
}

fn apply(host: &impl Host, act: Act) {
    match act {
        Act::Start => host.start(),
        Act::Stop => host.stop(),
        Act::Cancel => host.cancel(),
    }
}

/// Blocks on the tap until the module is switched off (or the tap ends).
fn run_worker(rx: Receiver<Arc<[f32]>>, host: impl Host, sh: Arc<Shared>, stop: Arc<AtomicBool>) {
    let mut ctl = Controller::new(sh.tuning());
    let mut active = false;
    while let Ok(frame) = rx.recv() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        sh.last_frame_ms.store(sh.now_ms(), Ordering::Relaxed);
        if !sh.mode_a.load(Ordering::Relaxed) || sh.paused.load(Ordering::Relaxed) {
            if active {
                active = false;
                sh.hearing.store(false, Ordering::Relaxed);
                if let Some(act) = ctl.reset(sh.tuning()) {
                    apply(&host, act);
                }
            }
            continue;
        }
        active = true;
        ctl.set_tuning(sh.tuning());
        let env = Env {
            state: host.state(),
            lockout: sh.now_ms() < sh.lock_until_ms.load(Ordering::Relaxed),
        };
        for (_, act) in ctl.feed(&frame, env) {
            apply(&host, act);
        }
        let det = ctl.detector();
        sh.hearing.store(det.speech(), Ordering::Relaxed);
        Shared::put(&sh.level_db, det.level_db());
        Shared::put(&sh.floor_db, det.floor_db());
        Shared::put(&sh.threshold_db, det.on_threshold_db());
    }
    // Switched off in the middle of a take of ours: end it normally.
    if ctl.owns_take() {
        host.stop();
    }
}

/// Tells the user once that hands-free cannot work in mic mode B.
fn check_mode(ctx: &ModuleContext, sh: &Shared) {
    if sh.mode_a.load(Ordering::Relaxed) {
        sh.warned.store(false, Ordering::Relaxed);
    } else if !sh.warned.swap(true, Ordering::Relaxed) {
        ctx.bus.publish(Event::Error {
            stage: NAME.into(),
            message: "Hands-free mode needs the microphone to stay open. Switch the microphone mode to \"always open\".".into(),
        });
    }
}

/// Make the listener match the mic mode: one worker with its tap while the
/// mode is "always open", none in mode B. A worker that is running when the
/// mode switches to B is flagged and leaves with the next frame (the next
/// take, or the switch back); none is started in B, so on/off cannot pile up.
fn sync_worker(ctx: &ModuleContext) -> Result<(), String> {
    let st = state();
    let mut slot = st.worker.lock().unwrap_or_else(|e| e.into_inner());
    if !st.shared.mode_a.load(Ordering::Relaxed) {
        if let Some(stop) = slot.take() {
            stop.store(true, Ordering::Release);
        }
        return Ok(());
    }
    if slot.is_some() {
        return Ok(());
    }
    // No core handles in unit tests and the self-test: nothing to listen to.
    let (Some(capture), Some(pipeline)) = (ctx.capture(), ctx.pipeline()) else {
        return Ok(());
    };
    let stop = Arc::new(AtomicBool::new(false));
    let (rx, sh, stop2, live) = (
        capture.tap(TAP_FRAMES),
        st.shared.clone(),
        stop.clone(),
        Live::new(),
    );
    std::thread::Builder::new()
        .name("vad".into())
        .spawn(move || {
            let _live = live;
            run_worker(rx, pipeline, sh, stop2)
        })
        .map_err(|e| format!("cannot start the hands-free listener: {e}"))?;
    *slot = Some(stop);
    Ok(())
}

pub struct Vad;

impl Module for Vad {
    fn name(&self) -> &'static str {
        NAME
    }

    fn default_enabled(&self) -> bool {
        false
    }

    fn init(&self, ctx: &ModuleContext) -> Result<(), String> {
        let sh = &state().shared;
        sh.refresh(&ctx.settings.get());
        sh.paused.store(false, Ordering::Relaxed);
        sh.hearing.store(false, Ordering::Relaxed);
        sh.last_frame_ms.store(sh.now_ms(), Ordering::Relaxed);
        check_mode(ctx, sh);
        sync_worker(ctx)
    }

    fn on_event(&self, ctx: &ModuleContext, event: &Event) {
        let sh = &state().shared;
        match event {
            Event::Pasted { .. } => sh
                .lock_until_ms
                .store(sh.now_ms() + LOCKOUT_MS, Ordering::Relaxed),
            Event::SettingsChanged => {
                sh.refresh(&ctx.settings.get());
                check_mode(ctx, sh);
                if let Err(e) = sync_worker(ctx) {
                    log::warn!("vad: {e}");
                }
            }
            _ => {}
        }
    }

    fn command(&self, ctx: &ModuleContext, method: &str, args: Value) -> Result<Value, String> {
        let sh = &state().shared;
        match method {
            "status" => {
                let s = ctx.settings.get();
                let mode_a = s.mic_mode == MicMode::AlwaysOpen;
                let paused = sh.paused.load(Ordering::Relaxed);
                let silent_for = sh
                    .now_ms()
                    .saturating_sub(sh.last_frame_ms.load(Ordering::Relaxed));
                let problem = if !mode_a {
                    Some("mic_mode")
                } else if !paused && silent_for > NO_AUDIO_MS {
                    Some("no_audio")
                } else {
                    None
                };
                let cfg: Config = s.module_config(NAME);
                Ok(json!({
                    "paused": paused,
                    "problem": problem,
                    "hearing": sh.hearing.load(Ordering::Relaxed),
                    "sensitivity": cfg.sensitivity.clamp(1, 5),
                    "preroll_ms": s.preroll_ms,
                    "preroll_needed_ms": NEEDED_PREROLL_MS,
                    "preroll_short": mode_a && s.preroll_ms < NEEDED_PREROLL_MS,
                    "level_db": Shared::get(&sh.level_db),
                    "floor_db": Shared::get(&sh.floor_db),
                    "threshold_db": Shared::get(&sh.threshold_db),
                }))
            }
            "pause" => {
                let on = args.get("on").and_then(Value::as_bool).unwrap_or(true);
                if sh.paused.swap(on, Ordering::Relaxed) != on {
                    ctx.bus.publish(Event::TrayChanged);
                }
                Ok(json!({ "paused": on }))
            }
            _ => Err(format!("{NAME}: unknown method '{method}'")),
        }
    }

    fn tray_items(&self, _ctx: &ModuleContext) -> Vec<TrayItem> {
        let paused = state().shared.paused.load(Ordering::Relaxed);
        vec![TrayItem {
            label: "Pause hands-free".into(),
            checked: Some(paused),
            method: "pause".into(),
            args: json!({ "on": !paused }),
        }]
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        let st = state();
        // The worker leaves on its next frame (at once in mode A; in mode B
        // when the next take delivers one) and drops its tap subscription.
        if let Some(stop) = st.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            stop.store(true, Ordering::Release);
        }
        st.shared.hearing.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::EventBus;
    use crate::core::settings::SettingsStore;
    use std::sync::mpsc::sync_channel;
    use std::time::Duration;

    /// Tests that use the module's static state run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ctx(extra: Value, mode: MicMode) -> ModuleContext {
        let mut s = Settings {
            mic_mode: mode,
            ..Settings::default()
        };
        let mut m = json!({"enabled": true});
        m.as_object_mut()
            .unwrap()
            .extend(extra.as_object().cloned().unwrap_or_default());
        s.modules.insert(NAME.into(), m);
        ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(s)),
            bus: Arc::new(EventBus::default()),
            data_dir: std::env::temp_dir(),
        }
    }

    #[derive(Clone, Default)]
    struct Fake {
        calls: Arc<Mutex<Vec<&'static str>>>,
        recording: Arc<AtomicBool>,
    }

    impl Host for Fake {
        fn state(&self) -> PipelineState {
            if self.recording.load(Ordering::SeqCst) {
                PipelineState::Recording
            } else {
                PipelineState::Idle
            }
        }
        fn start(&self) {
            self.calls.lock().unwrap().push("start");
            self.recording.store(true, Ordering::SeqCst);
        }
        fn stop(&self) {
            self.calls.lock().unwrap().push("stop");
            self.recording.store(false, Ordering::SeqCst);
        }
        fn cancel(&self) {
            self.calls.lock().unwrap().push("cancel");
            self.recording.store(false, Ordering::SeqCst);
        }
    }

    /// A tone burst that the detector takes for speech: 1 kHz, amplitude 0.2.
    fn tone(frames: usize) -> Vec<Arc<[f32]>> {
        (0..frames)
            .map(|f| {
                let v: Vec<f32> = (0..160)
                    .map(|i| {
                        let t = (f * 160 + i) as f32 / 16_000.0;
                        0.2 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin()
                            * (1.0 + 0.5 * (2.0 * std::f32::consts::PI * 4.0 * t).sin())
                    })
                    .collect();
                Arc::from(v.as_slice())
            })
            .collect()
    }

    fn quiet(frames: usize) -> Vec<Arc<[f32]>> {
        (0..frames).map(|_| Arc::from(vec![0.0f32; 160])).collect()
    }

    /// Runs the worker on a channel and returns what it asked the host to do.
    fn drive(sh: &Arc<Shared>, frames: Vec<Arc<[f32]>>) -> Vec<&'static str> {
        let (tx, rx) = sync_channel(frames.len().max(1));
        let host = Fake::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (h2, s2, st2) = (host.clone(), sh.clone(), stop.clone());
        let t = std::thread::spawn(move || run_worker(rx, h2, s2, st2));
        for f in frames {
            tx.send(f).unwrap();
        }
        drop(tx);
        t.join().unwrap();
        let calls = host.calls.lock().unwrap().clone();
        calls
    }

    fn speech_then_pause() -> Vec<Arc<[f32]>> {
        let mut f = quiet(50);
        f.extend(tone(100));
        f.extend(quiet(150));
        f
    }

    #[test]
    fn worker_starts_and_stops_a_take() {
        let sh = Arc::new(Shared::new());
        assert_eq!(drive(&sh, speech_then_pause()), ["start", "stop"]);
    }

    #[test]
    fn mode_b_and_pause_do_nothing() {
        let sh = Arc::new(Shared::new());
        sh.mode_a.store(false, Ordering::Relaxed);
        assert!(drive(&sh, speech_then_pause()).is_empty(), "mode B");
        let sh = Arc::new(Shared::new());
        sh.paused.store(true, Ordering::Relaxed);
        assert!(drive(&sh, speech_then_pause()).is_empty(), "paused");
    }

    #[test]
    fn a_fresh_paste_blocks_the_start() {
        let sh = Arc::new(Shared::new());
        sh.lock_until_ms.store(u64::MAX, Ordering::Relaxed);
        assert!(drive(&sh, speech_then_pause()).is_empty());
    }

    #[test]
    fn pause_ends_a_running_take_and_off_does_too() {
        let sh = Arc::new(Shared::new());
        let (tx, rx) = sync_channel(1000);
        let host = Fake::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (h2, s2, st2) = (host.clone(), sh.clone(), stop.clone());
        let t = std::thread::spawn(move || run_worker(rx, h2, s2, st2));
        let mut frames = quiet(50);
        frames.extend(tone(60));
        for f in frames {
            tx.send(f).unwrap();
        }
        let wait = |want: &'static str| {
            for _ in 0..200 {
                if host.calls.lock().unwrap().last() == Some(&want) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("never saw {want}: {:?}", host.calls.lock().unwrap());
        };
        wait("start");
        sh.paused.store(true, Ordering::Relaxed);
        tx.send(tone(1).remove(0)).unwrap();
        wait("stop");
        // Off in the middle of a take: stop flag, next frame ends the loop.
        sh.paused.store(false, Ordering::Relaxed);
        stop.store(true, Ordering::Release);
        tx.send(tone(1).remove(0)).unwrap();
        t.join().unwrap();
        assert_eq!(*host.calls.lock().unwrap(), ["start", "stop"]);
    }

    #[test]
    fn mode_b_is_reported_once_with_a_clear_message() {
        let _g = serial();
        let c = ctx(json!({}), MicMode::PushToTalk);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        c.bus.subscribe(move |e| {
            if let Event::Error { stage, message } = e {
                s2.lock().unwrap().push((stage.clone(), message.clone()));
            }
        });
        Vad.init(&c).unwrap();
        Vad.on_event(&c, &Event::SettingsChanged);
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 1, "{seen:?}");
            assert_eq!(seen[0].0, "vad");
            assert!(seen[0].1.contains("always open"));
        }
        let st = Vad.command(&c, "status", Value::Null).unwrap();
        assert_eq!(st["problem"], "mic_mode");
        // Back to mode A: the problem is gone and a later switch warns again.
        let a = ctx(json!({}), MicMode::AlwaysOpen);
        Vad.init(&a).unwrap();
        assert_eq!(
            Vad.command(&a, "status", Value::Null).unwrap()["problem"],
            Value::Null
        );
    }

    #[test]
    fn status_pause_and_unknown_method() {
        let _g = serial();
        let c = ctx(json!({"sensitivity": 9}), MicMode::AlwaysOpen);
        Vad.init(&c).unwrap();
        let st = Vad.command(&c, "status", Value::Null).unwrap();
        assert_eq!(st["sensitivity"], 5, "clamped");
        assert_eq!(st["preroll_short"], false);
        assert_eq!(st["preroll_needed_ms"], NEEDED_PREROLL_MS);
        let p = Vad.command(&c, "pause", json!({"on": true})).unwrap();
        assert_eq!(p["paused"], true);
        assert_eq!(
            Vad.command(&c, "status", Value::Null).unwrap()["paused"],
            true
        );
        assert!(Vad.command(&c, "nope", Value::Null).is_err());
        assert!(!Vad.default_enabled());
        // Init switches the pause off again.
        Vad.init(&c).unwrap();
        assert_eq!(
            Vad.command(&c, "status", Value::Null).unwrap()["paused"],
            false
        );
    }

    #[test]
    fn tray_entry_mirrors_the_pause_and_toggling_publishes_once() {
        let _g = serial();
        let c = ctx(json!({}), MicMode::AlwaysOpen);
        Vad.init(&c).unwrap();
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n2 = n.clone();
        c.bus.subscribe(move |e| {
            if matches!(e, Event::TrayChanged) {
                n2.fetch_add(1, Ordering::SeqCst);
            }
        });
        let item = Vad.tray_items(&c).remove(0);
        assert_eq!(item.label, "Pause hands-free");
        assert_eq!((item.checked, item.method.as_str()), (Some(false), "pause"));
        assert_eq!(item.args, json!({"on": true}));
        Vad.command(&c, "pause", item.args).unwrap();
        assert_eq!(n.load(Ordering::SeqCst), 1);
        let item = Vad.tray_items(&c).remove(0);
        assert_eq!(item.checked, Some(true));
        assert_eq!(item.args, json!({"on": false}));
        Vad.command(&c, "pause", json!({"on": true})).unwrap();
        assert_eq!(n.load(Ordering::SeqCst), 1, "no change, no event");
        Vad.command(&c, "pause", item.args).unwrap();
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn short_preroll_is_flagged() {
        let _g = serial();
        let c = ctx(json!({}), MicMode::AlwaysOpen);
        let mut s = c.settings.get();
        s.preroll_ms = 300;
        let c2 = ModuleContext {
            settings: Arc::new(SettingsStore::in_memory(s)),
            ..c
        };
        Vad.init(&c2).unwrap();
        assert_eq!(
            Vad.command(&c2, "status", Value::Null).unwrap()["preroll_short"],
            true
        );
    }

    /// A context with the real core handles and a capture fed with silence
    /// (10 ms per frame, as a microphone in mode A would deliver it).
    fn core_ctx(mode: MicMode) -> ModuleContext {
        use crate::core::audio::{AudioConfig, Capture};
        use crate::core::engine::Engine;
        use crate::core::pipeline::{Deps, Pipeline};
        use crate::core::CoreHandles;
        let mut c = ctx(json!({}), mode);
        let config = AudioConfig {
            mode,
            device: None,
            preroll_ms: 1500,
        };
        let (capture, _fed) = Capture::spawn_fed(config, vec![0.0; 16_000 * 20], 16_000);
        let engine = Engine::new(c.bus.clone(), std::env::temp_dir().join("tfl-vad-test"));
        let pipeline = Pipeline::spawn(Deps {
            capture: capture.clone(),
            engine: engine.clone(),
            settings: c.settings.clone(),
            bus: c.bus.clone(),
            stages: crate::modules::Registry::new(Vec::new()),
            paste: Arc::new(|_| Ok(None)),
        });
        c.bus.attach(CoreHandles {
            pipeline,
            engine,
            capture,
        });
        c.data_dir = std::env::temp_dir();
        c
    }

    fn workers_settle_to(n: usize) {
        for _ in 0..400 {
            if WORKERS.load(Ordering::SeqCst) == n {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("workers: {} instead of {n}", WORKERS.load(Ordering::SeqCst));
    }

    #[test]
    fn switching_on_and_off_in_mode_b_starts_no_worker() {
        let _g = serial();
        workers_settle_to(0);
        let c = core_ctx(MicMode::PushToTalk);
        for _ in 0..20 {
            Vad.init(&c).unwrap();
            Vad.shutdown(&c);
        }
        // Mode B has no frames between takes: a worker started here would
        // block in its first recv for good, and 20 of them pile up.
        assert_eq!(WORKERS.load(Ordering::SeqCst), 0, "a worker was started");
    }

    #[test]
    fn switching_on_and_off_in_mode_a_leaves_no_worker() {
        let _g = serial();
        workers_settle_to(0);
        let c = core_ctx(MicMode::AlwaysOpen);
        for _ in 0..20 {
            Vad.init(&c).unwrap();
            workers_settle_to(1);
            Vad.shutdown(&c);
            workers_settle_to(0); // it leaves with the next frame, 10 ms
        }
    }

    #[test]
    fn mode_switches_start_and_end_the_worker() {
        let _g = serial();
        workers_settle_to(0);
        let a = core_ctx(MicMode::AlwaysOpen);
        Vad.init(&a).unwrap();
        assert_eq!(WORKERS.load(Ordering::SeqCst), 1);
        // The user switches the microphone to push-to-talk: the worker is flagged
        // and leaves with the next frame; none is started for mode B.
        let mut b = a.clone();
        b.settings = Arc::new(SettingsStore::in_memory(Settings {
            mic_mode: MicMode::PushToTalk,
            ..a.settings.get()
        }));
        Vad.on_event(&b, &Event::SettingsChanged);
        workers_settle_to(0);
        // ... and back: one new worker.
        Vad.on_event(&a, &Event::SettingsChanged);
        assert_eq!(WORKERS.load(Ordering::SeqCst), 1);
        Vad.on_event(&a, &Event::SettingsChanged);
        assert_eq!(WORKERS.load(Ordering::SeqCst), 1, "not started twice");
        Vad.shutdown(&a);
        workers_settle_to(0);
    }
}
