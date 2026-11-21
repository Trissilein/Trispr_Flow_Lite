//! Live transcript: preview text while the key is held. Default OFF.
//!
//! While the pipeline is `Recording` the module listens to the capture tap
//! (16 kHz frames), and every second or so sends the take so far to the
//! speech engine as a *background* request. The answer is published as
//! `Event::Partial { text }`; the overlay shows it. The final text still comes
//! from the normal transcription of the whole take, so the preview may differ
//! in wording from what is pasted.
//!
//! Rules that keep the dictation first:
//! - No work outside `Recording`: the tap is subscribed when a take starts and
//!   dropped when it ends (the collector thread checks every 100 ms, because
//!   in mic mode B no frames arrive after the take). With the module on and
//!   nobody speaking nothing runs, no timer, no thread.
//! - `transcribe_background` never starts the engine and never queues:
//!   `busy` and `engine not running` are skipped without a word. At most one
//!   request in flight (the engine refuses a second).
//! - Requests run on their own thread. A take that ends does not wait for the
//!   request in flight; its answer is dropped. The dictation that follows
//!   starts after the grace time (default 300 ms) and waits for the request
//!   only if that is still running then.
//! - The pace follows the measured request time (`session.rs`), and a machine
//!   that needs more than 1.2 s per request switches the preview off.
//!
//! What the tap gives: frames from the moment of subscription. The take of the
//! pipeline also holds the pre-roll (mic mode A, up to `preroll_ms` before the
//! key press) and the few milliseconds before this module reacts to the state
//! change. The preview misses those; the final text has them. Core wish:
//! seed a new tap with the running take.
//!
//! `module_call` methods: `status` (stats of the last take).

#[cfg(test)]
mod real;
mod session;
mod window;

use super::{Module, ModuleContext};
use crate::core::engine::Engine;
use crate::core::events::{Event, EventBus};
use crate::core::pipeline::PipelineState;
use crate::core::settings::SettingsStore;
use serde_json::{json, Value};
use session::Session;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const NAME: &str = "live_transcript";
/// Frames the tap may hold for the collector (about 1.3 s).
const TAP_FRAMES: usize = 128;
/// How often the collector looks at the stop flag when no frames arrive.
const STOP_POLL: Duration = Duration::from_millis(100);

type Frames = Receiver<Arc<[f32]>>;

/// The engine as the preview sees it; a fake in tests.
trait Backend: Send + Sync {
    fn transcribe(&self, samples: &[f32]) -> Result<String, String>;
}

struct EngineBackend {
    engine: Arc<Engine>,
    settings: Arc<SettingsStore>,
    /// The dictation's prompt (vocabulary), read when the take starts.
    prompt: Option<String>,
}

impl Backend for EngineBackend {
    fn transcribe(&self, samples: &[f32]) -> Result<String, String> {
        self.engine
            .transcribe_background(&self.settings.get(), samples, self.prompt.as_deref())
            .map(|t| t.text)
    }
}

/// One take of the preview.
struct Take {
    stop: AtomicBool,
    /// Held while a partial is published and while `stop` is raised: after
    /// `end()` returns, no partial of this take can still come out.
    gate: Mutex<()>,
    session: Mutex<Session>,
    backend: Arc<dyn Backend>,
    bus: Arc<EventBus>,
    epoch: Instant,
}

impl Take {
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The newest take; kept after it ended for `status`.
static CURRENT: Mutex<Option<Arc<Take>>> = Mutex::new(None);
/// The engine answered too slowly: no preview until the module is switched on again.
static TOO_SLOW: AtomicBool = AtomicBool::new(false);
/// A preview text was published and the overlay may still show it.
static PUBLISHED: AtomicBool = AtomicBool::new(false);

/// Blocks on the tap until the take ends (or the tap does).
fn collect(take: Arc<Take>, rx: Frames) {
    while !take.stopped() {
        match rx.recv_timeout(STOP_POLL) {
            Ok(frame) => {
                if take.stopped() {
                    break;
                }
                let due = lock(&take.session).on_frame(take.now_ms(), &frame);
                if let Some(window) = due {
                    request(&take, window);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// The request runs on its own thread so the collector can stop at once.
fn request(take: &Arc<Take>, window: Vec<f32>) {
    let t = take.clone();
    let spawned = std::thread::Builder::new()
        .name("live-request".into())
        .spawn(move || {
            let res = t.backend.transcribe(&window);
            finish(&t, res);
        });
    if spawned.is_err() {
        finish(take, Err("no thread for the request".into()));
    }
}

fn finish(take: &Take, res: Result<String, String>) {
    let (text, slow) = {
        let mut s = lock(&take.session);
        (s.on_result(take.now_ms(), res), s.too_slow())
    };
    if slow && !TOO_SLOW.swap(true, Ordering::Relaxed) {
        log::warn!("live transcript: the engine is too slow for a preview, switched off");
    }
    // An answer that arrives after the take ended is dropped. Check and
    // publish under the gate: `end()` cannot slip in between.
    if let Some(text) = text {
        let _gate = lock(&take.gate);
        if !take.stopped() {
            PUBLISHED.store(true, Ordering::Relaxed);
            take.bus.publish(Event::Partial { text });
        }
    }
}

/// Stop the running take, if any. Idempotent. Returns when a partial that is
/// being published has been delivered; none follows.
fn end() {
    let take = lock(&CURRENT).clone();
    if let Some(t) = take {
        let _gate = lock(&t.gate);
        t.stop.store(true, Ordering::Release);
    }
}

/// The overlay may still show the last preview: tell it to drop it. Once.
fn clear_preview(bus: &EventBus) {
    if PUBLISHED.swap(false, Ordering::Relaxed) {
        bus.publish(Event::Partial {
            text: String::new(),
        });
    }
}

/// React to a pipeline state. `subscribe` is called only when a take starts
/// (and the preview is allowed): the tap and the engine handle.
fn on_state(
    state: PipelineState,
    bus: &Arc<EventBus>,
    subscribe: impl FnOnce() -> Option<(Frames, Arc<dyn Backend>)>,
) {
    end();
    if state != PipelineState::Recording || TOO_SLOW.load(Ordering::Relaxed) {
        return;
    }
    let Some((rx, backend)) = subscribe() else {
        return;
    };
    // The overlay may still show the last take's text.
    clear_preview(bus);
    let epoch = Instant::now();
    let take = Arc::new(Take {
        stop: AtomicBool::new(false),
        gate: Mutex::new(()),
        session: Mutex::new(Session::new(0)),
        backend,
        bus: bus.clone(),
        epoch,
    });
    *lock(&CURRENT) = Some(take.clone());
    let t = take.clone();
    let spawned = std::thread::Builder::new()
        .name("live-tap".into())
        .spawn(move || collect(t, rx));
    if let Err(e) = spawned {
        log::warn!("live transcript: cannot start the collector: {e}");
        take.stop.store(true, Ordering::Release);
    }
}

pub struct LiveTranscript;

impl Module for LiveTranscript {
    fn name(&self) -> &'static str {
        NAME
    }

    fn default_enabled(&self) -> bool {
        false
    }

    fn init(&self, _ctx: &ModuleContext) -> Result<(), String> {
        // Switching on is the way to try again after "too slow".
        TOO_SLOW.store(false, Ordering::Relaxed);
        end();
        Ok(())
    }

    fn on_event(&self, ctx: &ModuleContext, event: &Event) {
        if let Event::StateChanged { state } = event {
            on_state(*state, &ctx.bus, || {
                let (capture, engine) = (ctx.capture()?, ctx.engine()?);
                let backend = EngineBackend {
                    engine,
                    settings: ctx.settings.clone(),
                    prompt: ctx.engine_prompt(),
                };
                // tap_take: the pre-roll is in the preview too.
                Some((
                    capture.tap_take(TAP_FRAMES),
                    Arc::new(backend) as Arc<dyn Backend>,
                ))
            });
        }
    }

    fn command(&self, _ctx: &ModuleContext, method: &str, _args: Value) -> Result<Value, String> {
        match method {
            "status" => {
                let take = lock(&CURRENT).clone();
                let (stats, interval) = match &take {
                    Some(t) => {
                        let s = lock(&t.session);
                        (Some(s.stats.clone()), s.interval_ms())
                    }
                    None => (None, 0),
                };
                Ok(json!({
                    "too_slow": TOO_SLOW.load(Ordering::Relaxed),
                    "last_take": stats.map(|s| json!({
                        "requests": s.requests,
                        "answers": s.answers,
                        "skipped": s.skipped,
                        "mean_ms": if s.answers > 0 { s.total_ms / s.answers as u64 } else { 0 },
                        "interval_ms": interval,
                    })),
                }))
            }
            _ => Err(format!("{NAME}: unknown method '{method}'")),
        }
    }

    fn shutdown(&self, ctx: &ModuleContext) {
        end();
        // Switched off while a take runs: the overlay must not keep the preview.
        clear_preview(&ctx.bus);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::{sync_channel, SyncSender};

    /// Tests share the module's statics: one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn reset() {
        end();
        TOO_SLOW.store(false, Ordering::Relaxed);
        PUBLISHED.store(false, Ordering::Relaxed);
    }

    /// Answers from a list; can be held back to play a slow request.
    struct Fake {
        answers: Mutex<Vec<Result<String, String>>>,
        calls: AtomicUsize,
        gate: Mutex<Option<Receiver<()>>>,
    }

    impl Fake {
        fn new(answers: &[Result<&str, &str>]) -> Arc<Self> {
            Arc::new(Self {
                answers: Mutex::new(
                    answers
                        .iter()
                        .rev()
                        .map(|a| a.map(String::from).map_err(String::from))
                        .collect(),
                ),
                calls: AtomicUsize::new(0),
                gate: Mutex::new(None),
            })
        }
    }

    impl Backend for Fake {
        fn transcribe(&self, _samples: &[f32]) -> Result<String, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(gate) = lock(&self.gate).take() {
                let _ = gate.recv();
            }
            lock(&self.answers).pop().unwrap_or(Err("busy".into()))
        }
    }

    fn bus_log() -> (Arc<EventBus>, Arc<Mutex<Vec<Event>>>) {
        let bus = Arc::new(EventBus::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        bus.subscribe(move |e| lock(&s2).push(e.clone()));
        (bus, seen)
    }

    fn partials(seen: &Mutex<Vec<Event>>) -> Vec<String> {
        lock(seen)
            .iter()
            .filter_map(|e| match e {
                Event::Partial { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn loud(ms: usize) -> Vec<Arc<[f32]>> {
        (0..ms / 10)
            .map(|_| {
                let v: Vec<f32> = (0..160)
                    .map(|i| 0.2 * (i as f32 * 2.0 * std::f32::consts::PI * 1000.0 / 16000.0).sin())
                    .collect();
                Arc::from(v.as_slice())
            })
            .collect()
    }

    fn wait(what: &str, f: impl Fn() -> bool) {
        for _ in 0..400 {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timeout: {what}");
    }

    /// Start a take with a channel as the tap.
    fn start(bus: &Arc<EventBus>, backend: Arc<Fake>) -> SyncSender<Arc<[f32]>> {
        let (tx, rx) = sync_channel(1024);
        on_state(PipelineState::Recording, bus, || {
            Some((rx, backend as Arc<dyn Backend>))
        });
        tx
    }

    #[test]
    fn no_tap_and_no_thread_outside_recording() {
        let _g = serial();
        reset();
        let (bus, _) = bus_log();
        let subscribed = AtomicUsize::new(0);
        for s in [
            PipelineState::Idle,
            PipelineState::Transcribing,
            PipelineState::Refining,
            PipelineState::Pasting,
            PipelineState::Idle,
        ] {
            on_state(s, &bus, || {
                subscribed.fetch_add(1, Ordering::SeqCst);
                None
            });
        }
        assert_eq!(
            subscribed.load(Ordering::SeqCst),
            0,
            "idle states never subscribe"
        );
        on_state(PipelineState::Recording, &bus, || {
            subscribed.fetch_add(1, Ordering::SeqCst);
            None
        });
        assert_eq!(
            subscribed.load(Ordering::SeqCst),
            1,
            "one subscription per take"
        );
    }

    #[test]
    fn without_core_handles_nothing_starts() {
        let _g = serial();
        let (bus, _) = bus_log();
        let ctx = ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(Default::default())),
            bus: bus.clone(),
            data_dir: std::env::temp_dir(),
        };
        LiveTranscript.init(&ctx).unwrap();
        LiveTranscript.on_event(
            &ctx,
            &Event::StateChanged {
                state: PipelineState::Recording,
            },
        );
        LiveTranscript.shutdown(&ctx);
        assert!(!LiveTranscript.default_enabled());
    }

    #[test]
    fn answers_become_partial_events_and_the_end_stops_everything() {
        let _g = serial();
        reset();
        let (bus, seen) = bus_log();
        let fake = Fake::new(&[Ok(" Hello there friend"), Ok("Hello there friend again")]);
        let tx = start(&bus, fake.clone());
        for f in loud(1100) {
            tx.send(f).unwrap();
        }
        wait("first partial", || {
            partials(&seen) == ["Hello there friend"]
        });
        // The take ends: the collector leaves and drops the tap.
        on_state(PipelineState::Transcribing, &bus, || None);
        wait("tap dropped", || tx.send(loud(10).remove(0)).is_err());
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
        assert_eq!(partials(&seen), ["Hello there friend"]);
        // Nothing of the take is left running: the collector and the request
        // thread are gone, only the status slot holds the take.
        let take = lock(&CURRENT).clone().unwrap();
        wait("no thread holds the take", || Arc::strong_count(&take) == 2);
    }

    #[test]
    fn a_request_in_flight_does_not_hold_up_the_end_and_its_answer_is_dropped() {
        let _g = serial();
        reset();
        let (bus, seen) = bus_log();
        let fake = Fake::new(&[Ok("late text")]);
        let (release, gate) = sync_channel(1);
        *lock(&fake.gate) = Some(gate);
        let tx = start(&bus, fake.clone());
        for f in loud(1100) {
            tx.send(f).unwrap();
        }
        wait("request started", || fake.calls.load(Ordering::SeqCst) == 1);
        let t0 = Instant::now();
        on_state(PipelineState::Transcribing, &bus, || None);
        wait("tap dropped", || tx.send(loud(10).remove(0)).is_err());
        assert!(
            t0.elapsed() < Duration::from_millis(400),
            "stop took {:?} while a request was running",
            t0.elapsed()
        );
        release.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(partials(&seen).is_empty(), "{:?}", partials(&seen));
    }

    #[test]
    fn busy_and_engine_not_running_stay_silent() {
        let _g = serial();
        reset();
        let (bus, seen) = bus_log();
        let fake = Fake::new(&[Err("busy"), Err("engine not running")]);
        let tx = start(&bus, fake.clone());
        for f in loud(1100) {
            tx.send(f).unwrap();
        }
        wait("request", || fake.calls.load(Ordering::SeqCst) == 1);
        std::thread::sleep(Duration::from_millis(50));
        on_state(PipelineState::Idle, &bus, || None);
        assert!(partials(&seen).is_empty());
        assert!(!lock(&seen).iter().any(|e| matches!(e, Event::Error { .. })));
        let st = LiveTranscript
            .command(
                &ModuleContext {
                    app: None,
                    settings: Arc::new(SettingsStore::in_memory(Default::default())),
                    bus: bus.clone(),
                    data_dir: std::env::temp_dir(),
                },
                "status",
                Value::Null,
            )
            .unwrap();
        assert_eq!(st["last_take"]["skipped"], 1);
        assert_eq!(st["too_slow"], false);
    }

    #[test]
    fn the_next_take_clears_the_old_preview_once() {
        let _g = serial();
        reset();
        let (bus, seen) = bus_log();
        let fake = Fake::new(&[Ok("first take today")]);
        // Wait for the event itself, not for a guessed time: under load the
        // request thread can take seconds to get its turn.
        let (ping, pinged) = std::sync::mpsc::channel();
        bus.subscribe(move |e| {
            if matches!(e, Event::Partial { .. }) {
                let _ = ping.send(());
            }
        });
        let tx = start(&bus, fake);
        for f in loud(1100) {
            tx.send(f).unwrap();
        }
        pinged
            .recv_timeout(Duration::from_secs(60))
            .expect("the first partial never came");
        assert_eq!(partials(&seen), ["First take today"]);
        on_state(PipelineState::Idle, &bus, || None);
        let _tx2 = start(&bus, Fake::new(&[]));
        assert_eq!(partials(&seen), ["First take today", ""]);
        on_state(PipelineState::Idle, &bus, || None);
        let _tx3 = start(&bus, Fake::new(&[]));
        assert_eq!(
            partials(&seen),
            ["First take today", ""],
            "cleared only once"
        );
        on_state(PipelineState::Idle, &bus, || None);
    }

    #[test]
    fn too_slow_switches_off_until_the_module_is_switched_on_again() {
        let _g = serial();
        TOO_SLOW.store(true, Ordering::Relaxed);
        let (bus, _) = bus_log();
        let n = AtomicUsize::new(0);
        on_state(PipelineState::Recording, &bus, || {
            n.fetch_add(1, Ordering::SeqCst);
            None
        });
        assert_eq!(n.load(Ordering::SeqCst), 0);
        let ctx = ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(Default::default())),
            bus,
            data_dir: std::env::temp_dir(),
        };
        LiveTranscript.init(&ctx).unwrap();
        assert!(!TOO_SLOW.load(Ordering::Relaxed));
    }

    #[test]
    fn unknown_method_is_an_error() {
        let ctx = ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(Default::default())),
            bus: Arc::new(EventBus::default()),
            data_dir: std::env::temp_dir(),
        };
        assert!(LiveTranscript.command(&ctx, "nope", Value::Null).is_err());
    }

    fn ctx_on(bus: &Arc<EventBus>) -> ModuleContext {
        ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(Default::default())),
            bus: bus.clone(),
            data_dir: std::env::temp_dir(),
        }
    }

    #[test]
    fn switching_off_during_a_take_clears_the_preview() {
        let _g = serial();
        reset();
        let (bus, seen) = bus_log();
        let (ping, pinged) = std::sync::mpsc::channel();
        bus.subscribe(move |e| {
            if matches!(e, Event::Partial { .. }) {
                let _ = ping.send(());
            }
        });
        let tx = start(&bus, Fake::new(&[Ok("Hello there friend")]));
        for f in loud(1100) {
            tx.send(f).unwrap();
        }
        pinged
            .recv_timeout(Duration::from_secs(60))
            .expect("no partial");
        assert!(PUBLISHED.load(Ordering::Relaxed));
        // The take is still running (the state never left Recording).
        LiveTranscript.shutdown(&ctx_on(&bus));
        assert_eq!(partials(&seen), ["Hello there friend", ""]);
        assert!(!PUBLISHED.load(Ordering::Relaxed));
        // And once only: a second shutdown has nothing to clear.
        LiveTranscript.shutdown(&ctx_on(&bus));
        assert_eq!(partials(&seen).len(), 2);
        wait("tap dropped", || tx.send(loud(10).remove(0)).is_err());
    }

    #[test]
    fn no_partial_comes_out_after_end_returns() {
        let _g = serial();
        reset();
        let (bus, seen) = bus_log();
        // A slow listener: the partial is "in flight" while end() is called.
        let (inside, entered) = std::sync::mpsc::channel();
        let delivered = Arc::new(AtomicBool::new(false));
        let d2 = delivered.clone();
        bus.subscribe(move |e| {
            if matches!(e, Event::Partial { text } if !text.is_empty()) {
                let _ = inside.send(());
                std::thread::sleep(Duration::from_millis(200));
                d2.store(true, Ordering::SeqCst);
            }
        });
        let tx = start(&bus, Fake::new(&[Ok("Hello there friend")]));
        for f in loud(1100) {
            tx.send(f).unwrap();
        }
        entered
            .recv_timeout(Duration::from_secs(60))
            .expect("no partial");
        end();
        assert!(
            delivered.load(Ordering::SeqCst),
            "end() returned while a partial was still being delivered"
        );
        assert_eq!(partials(&seen).len(), 1);
    }
}
