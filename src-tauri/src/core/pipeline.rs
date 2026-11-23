//! The dictation state machine, in one place:
//! Idle -> Recording -> Transcribing -> [Refining] -> Pasting -> Idle.
//!
//! `Machine` is pure: inputs in, actions out, fully tested. `Pipeline` runs
//! it on one thread that blocks on a channel (no timer at idle) and executes
//! slow actions on short-lived worker threads that report back as inputs.
//! A worker that cannot be spawned reports its failure as an input too, so
//! the machine never waits forever.

use crate::core::audio::{Capture, Captured};
use crate::core::cleanup::{self, AudioInfo};
use crate::core::dictation::{Dictation, RunningStats, StageTrace, Stats};
use crate::core::engine::{Engine, Transcript};
use crate::core::events::{Event, EventBus};
use crate::core::settings::SettingsStore;
use serde::Serialize;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Presses shorter than this are accidents and are ignored.
pub const MIN_HOLD_MS: u64 = 250;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineState {
    Idle,
    Recording,
    Transcribing,
    Refining,
    Pasting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Ptt,
    Toggle,
    /// Started by a module (VAD) through `Pipeline::start_take`.
    External,
}

#[derive(Debug)]
pub enum Input {
    PttDown {
        at_ms: u64,
    },
    PttUp {
        at_ms: u64,
    },
    Toggle {
        at_ms: u64,
    },
    /// A module starts or ends a take (`Pipeline::start_take`, `stop_take`).
    #[allow(dead_code)] // module API, used from wave 3 on
    ExternalStart {
        at_ms: u64,
    },
    #[allow(dead_code)] // module API, used from wave 3 on
    ExternalStop {
        at_ms: u64,
    },
    /// Esc, or `Pipeline::cancel_take`: discard the running take.
    Cancel,
    /// The take reached `max_take_s`.
    TimeLimit {
        at_ms: u64,
    },
    CaptureFailed(String),
    Captured(Captured),
    Transcribed(Result<Transcript, String>),
    /// The engine was restarted for this dictation (it failed or had ended).
    EngineRestarted,
    /// The text after all stages, and what each stage did.
    Refined(String, Vec<StageTrace>),
    /// `Ok(target)`: the window the text went to, if known.
    Pasted(Result<Option<isize>, String>),
}

/// How the text stages of one dictation run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageKind {
    /// No stage: straight to Pasting.
    None,
    /// Only quick stages (vocabulary): they run, the state stays Transcribing.
    Silent,
    /// At least one stage takes noticeable time (refinement): state Refining.
    Visible,
}

impl From<bool> for StageKind {
    fn from(visible: bool) -> Self {
        if visible {
            StageKind::Visible
        } else {
            StageKind::None
        }
    }
}

/// The paste step; `paste::paste` in the app, a recorder in the self-test.
pub type PasteFn = Arc<dyn Fn(&str) -> Result<Option<isize>, String> + Send + Sync>;

impl Input {
    /// Variant name for logs; never the text or audio inside.
    pub fn kind(&self) -> &'static str {
        match self {
            Input::PttDown { .. } => "PttDown",
            Input::PttUp { .. } => "PttUp",
            Input::Toggle { .. } => "Toggle",
            Input::ExternalStart { .. } => "ExternalStart",
            Input::ExternalStop { .. } => "ExternalStop",
            Input::Cancel => "Cancel",
            Input::TimeLimit { .. } => "TimeLimit",
            Input::CaptureFailed(_) => "CaptureFailed",
            Input::Captured(_) => "Captured",
            Input::Transcribed(_) => "Transcribed",
            Input::EngineRestarted => "EngineRestarted",
            Input::Refined(..) => "Refined",
            Input::Pasted(_) => "Pasted",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Action {
    StartCapture,
    FinishCapture,
    CancelCapture,
    Transcribe(Vec<f32>),
    Refine(String),
    Paste(String),
    Publish(Event),
}

/// Hooks that modules offer to the pipeline. Core does not know which
/// module answers. New methods always get a default.
pub trait TextStages: Send + Sync {
    /// True when an enabled module will transform the text.
    fn has_stage(&self) -> bool;
    /// True when one of those stages takes noticeable time (state Refining).
    fn visible_stage(&self) -> bool {
        self.has_stage()
    }
    /// Run all stages; returns the input text when a stage fails or misses its deadline.
    fn run(&self, text: &str) -> String;
    /// Like `run`, and says what each stage did (the dictation protocol).
    fn run_traced(&self, text: &str) -> (String, Vec<StageTrace>) {
        (self.run(text), Vec::new())
    }
    /// Prompt for Whisper (vocabulary), joined from enabled modules.
    fn engine_prompt(&self) -> Option<String> {
        None
    }
    /// A path an enabled module provides for `key` (`engine_dir`,
    /// `model_path`, or a module setting such as
    /// `modules.refinement.model_path`).
    fn resolve_path(&self, _key: &str) -> Option<std::path::PathBuf> {
        None
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug)]
pub struct Machine {
    pub state: PipelineState,
    trigger: Trigger,
    pressed_at: u64,
    peak_rms: f32,
    voiced_ms: u64,
    id: u64,
    pasted_chars: usize,
    stage: StageKind,
    /// The protocol of the running take, sent as `dictation_done` at its end.
    take: Dictation,
    stats: RunningStats,
}

impl Default for Machine {
    fn default() -> Self {
        Self {
            state: PipelineState::Idle,
            trigger: Trigger::Ptt,
            pressed_at: 0,
            peak_rms: 0.0,
            voiced_ms: 0,
            id: 0,
            pasted_chars: 0,
            stage: StageKind::None,
            take: Dictation::default(),
            stats: RunningStats::default(),
        }
    }
}

impl Machine {
    fn go(&mut self, state: PipelineState, out: &mut Vec<Action>) {
        self.state = state;
        out.push(Action::Publish(Event::StateChanged { state }));
    }

    /// End of every take: the protocol, then idle.
    fn finish(&mut self, outcome: &'static str, reason: Option<String>, out: &mut Vec<Action>) {
        let mut d = std::mem::take(&mut self.take);
        d.outcome = outcome;
        d.reason = reason;
        d.stats = self.stats.add(&d);
        out.push(Action::Publish(Event::DictationDone(Box::new(d))));
        self.go(PipelineState::Idle, out);
    }

    fn drop_take(&mut self, reason: &str, out: &mut Vec<Action>) {
        out.push(Action::Publish(Event::Dropped {
            reason: reason.into(),
        }));
        self.finish("dropped", Some(reason.into()), out);
    }

    fn fail(&mut self, stage: &str, message: String, out: &mut Vec<Action>) {
        let reason = format!("{stage}: {message}");
        out.push(Action::Publish(Event::Error {
            stage: stage.into(),
            message,
        }));
        self.finish("failed", Some(reason), out);
    }

    /// `stages` is read when a take starts and holds for that dictation.
    pub fn on(&mut self, input: Input, stages: impl Into<StageKind>) -> Vec<Action> {
        let with_stage = stages.into();
        use PipelineState as S;
        use Trigger as T;
        let mut out = Vec::new();
        match (self.state, input) {
            (S::Idle, Input::PttDown { at_ms }) => self.begin(T::Ptt, at_ms, with_stage, &mut out),
            (S::Idle, Input::Toggle { at_ms }) => {
                self.begin(T::Toggle, at_ms, with_stage, &mut out)
            }
            (S::Idle, Input::ExternalStart { at_ms }) => {
                self.begin(T::External, at_ms, with_stage, &mut out)
            }
            (S::Recording, Input::PttUp { at_ms }) if self.trigger == T::Ptt => {
                self.end(at_ms, &mut out)
            }
            // The toggle key also ends a take a module started (hands-free).
            (S::Recording, Input::Toggle { at_ms }) if self.trigger != T::Ptt => {
                self.end(at_ms, &mut out)
            }
            (S::Recording, Input::ExternalStop { at_ms }) if self.trigger != T::Ptt => {
                self.end(at_ms, &mut out)
            }
            (S::Recording, Input::TimeLimit { at_ms }) => {
                log::info!("pipeline: take reached the time limit");
                self.end(at_ms, &mut out)
            }
            (S::Recording, Input::Cancel) => {
                out.push(Action::CancelCapture);
                out.push(Action::Publish(Event::Dropped {
                    reason: "cancelled".into(),
                }));
                self.finish("cancelled", None, &mut out);
            }
            (S::Recording | S::Transcribing, Input::CaptureFailed(msg)) => {
                self.fail("microphone", msg, &mut out)
            }
            (S::Transcribing, Input::Captured(c)) => {
                self.peak_rms = c.peak_rms;
                self.voiced_ms = c.voiced_ms;
                out.push(Action::Transcribe(c.samples));
            }
            (S::Transcribing, Input::EngineRestarted) => self.take.engine_restarts += 1,
            (S::Transcribing, Input::Transcribed(Err(msg))) => {
                self.fail("transcription", msg, &mut out)
            }
            (S::Transcribing, Input::Transcribed(Ok(t))) => {
                let text = cleanup::clean(&t.text);
                // A module's take has no key hold: its length is the
                // detector's, so short-take rules use the voiced time.
                let held_ms = match self.trigger {
                    T::External => self.voiced_ms,
                    _ => self.take.take_ms,
                };
                let info = AudioInfo {
                    held_ms,
                    peak_rms: self.peak_rms,
                };
                self.take.language = t.language;
                self.take.transcribe_ms = Some(t.ms);
                self.take.whisper_model = t.model;
                self.take.raw = Some(t.text);
                self.take.cleaned = Some(text.clone());
                if let Some(reason) = cleanup::drop_reason(&text, info) {
                    self.drop_take(reason, &mut out);
                } else if self.stage != StageKind::None {
                    if self.stage == StageKind::Visible {
                        self.go(S::Refining, &mut out);
                    }
                    out.push(Action::Refine(text));
                } else {
                    self.deliver(text, &mut out);
                }
            }
            (S::Refining, Input::Refined(text, traces))
            | (S::Transcribing, Input::Refined(text, traces))
                if self.stage != StageKind::None =>
            {
                // Refinement time: stages that ran and take noticeable time.
                let ran: Vec<f64> = traces
                    .iter()
                    .filter(|t| !t.silent && t.outcome != "skipped")
                    .map(|t| t.ms)
                    .collect();
                if !ran.is_empty() {
                    self.take.refine_ms = Some(ran.iter().sum::<f64>().round() as u64);
                }
                self.take.stages = traces;
                self.deliver(text, &mut out);
            }
            (S::Pasting, Input::Pasted(Ok(target))) => {
                out.push(Action::Publish(Event::Pasted {
                    chars: self.pasted_chars,
                    id: self.id,
                    target,
                }));
                self.finish("pasted", None, &mut out)
            }
            (S::Pasting, Input::Pasted(Err(msg))) => self.fail("paste", msg, &mut out),
            // Only the variant name: inputs carry dictated text and audio.
            (_, other) => log::debug!("pipeline: ignored {} in {:?}", other.kind(), self.state),
        }
        out
    }

    fn begin(&mut self, trigger: Trigger, at_ms: u64, stage: StageKind, out: &mut Vec<Action>) {
        self.trigger = trigger;
        self.pressed_at = at_ms;
        self.stage = stage;
        self.take = Dictation {
            at_ms: unix_ms(),
            ..Dictation::default()
        };
        // State first: the level meter started by StartCapture runs while Recording.
        self.go(PipelineState::Recording, out);
        out.push(Action::StartCapture);
    }

    fn end(&mut self, at_ms: u64, out: &mut Vec<Action>) {
        self.take.take_ms = at_ms.saturating_sub(self.pressed_at);
        if self.take.take_ms < MIN_HOLD_MS {
            out.push(Action::CancelCapture);
            self.drop_take("too_short", out);
        } else {
            out.push(Action::FinishCapture);
            self.go(PipelineState::Transcribing, out);
        }
    }

    fn deliver(&mut self, text: String, out: &mut Vec<Action>) {
        self.pasted_chars = text.chars().count();
        self.id += 1;
        self.take.id = Some(self.id);
        self.take.text = Some(text.clone());
        out.push(Action::Publish(Event::TextReady {
            raw: self.take.raw.clone().unwrap_or_default(),
            text: text.clone(),
            id: self.id,
            duration_ms: self.take.take_ms,
            language: self.take.language.clone(),
            at_ms: self.take.at_ms,
        }));
        self.go(PipelineState::Pasting, out);
        out.push(Action::Paste(text));
    }
}

/// Runs the machine. Shared handle: hotkeys and modules send inputs.
pub struct Pipeline {
    tx: Mutex<Sender<Input>>,
    state: Arc<Mutex<PipelineState>>,
    /// Figures of the last `dictation_done`, for `get_status`.
    stats: Arc<Mutex<Stats>>,
    epoch: Instant,
}

pub struct Deps {
    pub capture: Arc<Capture>,
    pub engine: Arc<Engine>,
    pub settings: Arc<SettingsStore>,
    pub bus: Arc<EventBus>,
    pub stages: Arc<dyn TextStages>,
    pub paste: PasteFn,
}

impl Pipeline {
    pub fn spawn(deps: Deps) -> Arc<Self> {
        let (tx, rx) = channel::<Input>();
        let state = Arc::new(Mutex::new(PipelineState::Idle));
        let stats = Arc::new(Mutex::new(Stats::default()));
        let pipeline = Arc::new(Self {
            tx: Mutex::new(tx.clone()),
            state: state.clone(),
            stats: stats.clone(),
            epoch: Instant::now(),
        });
        let epoch = pipeline.epoch;
        let spawned = std::thread::Builder::new()
            .name("pipeline".into())
            .spawn(move || {
                let mut machine = Machine::default();
                while let Ok(input) = rx.recv() {
                    let with_stage = match machine.state {
                        PipelineState::Idle if deps.stages.visible_stage() => StageKind::Visible,
                        PipelineState::Idle if deps.stages.has_stage() => StageKind::Silent,
                        _ => StageKind::None,
                    };
                    for action in machine.on(input, with_stage) {
                        if let Action::Publish(Event::DictationDone(d)) = &action {
                            *stats.lock().unwrap_or_else(|e| e.into_inner()) = d.stats.clone();
                        }
                        execute(action, &deps, &tx, &state, epoch);
                    }
                }
            });
        if let Err(e) = spawned {
            log::error!("pipeline: cannot spawn the pipeline thread: {e}");
        }
        pipeline
    }

    pub fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    pub fn send(&self, input: Input) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(input);
    }

    pub fn state(&self) -> PipelineState {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counters and running averages of this app run.
    pub fn stats(&self) -> Stats {
        self.stats.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// For modules (VAD): start a take as if the toggle key was pressed.
    /// Ignored unless the pipeline is idle.
    #[allow(dead_code)] // module API, used from wave 3 on
    pub fn start_take(&self) {
        self.send(Input::ExternalStart {
            at_ms: self.now_ms(),
        });
    }

    /// End a take started by `start_take` or the toggle key; it is transcribed
    /// and pasted. A push-to-talk take ends only with its key.
    #[allow(dead_code)] // module API, used from wave 3 on
    pub fn stop_take(&self) {
        self.send(Input::ExternalStop {
            at_ms: self.now_ms(),
        });
    }

    /// Discard the running take (also bound to Esc while recording).
    pub fn cancel_take(&self) {
        self.send(Input::Cancel);
    }
}

/// Run `f` on a new thread; if the OS refuses the thread, run `fallback`
/// right here so the machine still gets an answer.
fn worker_or(
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    name: &str,
    f: impl FnOnce() + Send + 'static,
    fallback: impl FnOnce(),
) {
    if let Err(e) = spawn(Box::new(f)) {
        log::error!("pipeline: cannot spawn {name}: {e}");
        fallback();
    }
}

fn os_spawn(name: &str) -> impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()> + '_ {
    move |f| {
        std::thread::Builder::new()
            .name(name.into())
            .spawn(f)
            .map(|_| ())
    }
}

fn worker(name: &str, tx: &Sender<Input>, f: impl FnOnce() + Send + 'static, fail: Input) {
    worker_or(os_spawn(name), name, f, || {
        let _ = tx.send(fail);
    });
}

fn execute(
    action: Action,
    d: &Deps,
    tx: &Sender<Input>,
    state: &Arc<Mutex<PipelineState>>,
    epoch: Instant,
) {
    let no_thread = |what: &str| format!("could not start the {what} (system out of threads)");
    match action {
        Action::StartCapture => {
            if let Err(e) = d.capture.start() {
                let _ = tx.send(Input::CaptureFailed(e));
                return;
            }
            let settings = d.settings.get();
            let limit = Duration::from_secs(settings.max_take_s as u64);
            d.engine.warm_async(settings);
            // Level meter and time limit, only while recording.
            let (capture, bus, st, tx2) =
                (d.capture.clone(), d.bus.clone(), state.clone(), tx.clone());
            let started = Instant::now();
            let level = move || {
                while *st.lock().unwrap_or_else(|e| e.into_inner()) == PipelineState::Recording {
                    if started.elapsed() >= limit {
                        let at_ms = epoch.elapsed().as_millis() as u64;
                        let _ = tx2.send(Input::TimeLimit { at_ms });
                        return;
                    }
                    bus.publish(Event::Level {
                        rms: capture.level(),
                    });
                    std::thread::sleep(Duration::from_millis(50));
                }
            };
            worker_or(os_spawn("level"), "level", level, || {
                log::warn!("pipeline: no level meter and no time limit for this take");
            });
        }
        Action::FinishCapture => {
            let (capture, tx2, grace) = (d.capture.clone(), tx.clone(), d.settings.get().grace_ms);
            let f = move || {
                let _ = tx2.send(match capture.finish(grace) {
                    Ok(c) => Input::Captured(c),
                    Err(e) => Input::CaptureFailed(e),
                });
            };
            worker(
                "finish",
                tx,
                f,
                Input::CaptureFailed(no_thread("recording end")),
            );
        }
        Action::CancelCapture => d.capture.cancel(),
        Action::Transcribe(samples) => {
            let (engine, tx2, settings) = (d.engine.clone(), tx.clone(), d.settings.get());
            let prompt = d.stages.engine_prompt();
            let f = move || {
                let restarted = || {
                    let _ = tx2.send(Input::EngineRestarted);
                };
                let r = engine.transcribe_with(&settings, &samples, prompt.as_deref(), &restarted);
                let _ = tx2.send(Input::Transcribed(r));
            };
            worker(
                "transcribe",
                tx,
                f,
                Input::Transcribed(Err(no_thread("transcription"))),
            );
        }
        Action::Refine(text) => {
            let (stages, tx2, raw) = (d.stages.clone(), tx.clone(), text.clone());
            let f = move || {
                let (text, traces) = stages.run_traced(&text);
                let _ = tx2.send(Input::Refined(text, traces));
            };
            // Without a thread the text goes out unrefined.
            worker("refine", tx, f, Input::Refined(raw, Vec::new()));
        }
        Action::Paste(text) => {
            let (tx2, paste) = (tx.clone(), d.paste.clone());
            let f = move || {
                let _ = tx2.send(Input::Pasted(paste(&text)));
            };
            worker("paste", tx, f, Input::Pasted(Err(no_thread("paste"))));
        }
        Action::Publish(event) => {
            if let Event::StateChanged { state: s } = &event {
                *state.lock().unwrap_or_else(|e| e.into_inner()) = *s;
            }
            if let Event::Error { stage, message } = &event {
                log::warn!("pipeline: {stage} failed: {message}");
            }
            d.bus.publish(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PipelineState as S;

    const JFK: &str = " And so, my fellow Americans, ask not what your country can do for you.";

    fn states(actions: &[Action]) -> Vec<PipelineState> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Publish(Event::StateChanged { state }) => Some(*state),
                _ => None,
            })
            .collect()
    }

    fn tr(text: &str) -> Transcript {
        Transcript {
            text: text.into(),
            language: Some("english".into()),
            ms: 120,
            model: Some("ggml-test.bin".into()),
        }
    }

    /// (raw, text, duration_ms, language) of the TextReady event, if any.
    fn ready(actions: &[Action]) -> Option<(String, String, u64, Option<String>, u64)> {
        actions.iter().find_map(|a| match a {
            Action::Publish(Event::TextReady {
                raw,
                text,
                duration_ms,
                language,
                id,
                at_ms,
            }) => {
                assert!(*at_ms > 0);
                Some((
                    raw.clone(),
                    text.clone(),
                    *duration_ms,
                    language.clone(),
                    *id,
                ))
            }
            _ => None,
        })
    }

    fn loud(samples: usize) -> Captured {
        Captured {
            samples: vec![0.1; samples],
            peak_rms: 0.2,
            voiced_ms: 1500,
        }
    }

    /// Drive a full push-to-talk dictation; returns all actions.
    fn ptt_run(m: &mut Machine, stage: bool, text: &str) -> Vec<Action> {
        let mut all = m.on(Input::PttDown { at_ms: 0 }, stage);
        all.extend(m.on(Input::PttUp { at_ms: 2000 }, stage));
        all.extend(m.on(Input::Captured(loud(16)), stage));
        all.extend(m.on(Input::Transcribed(Ok(tr(text))), stage));
        all
    }

    #[test]
    fn ptt_happy_path_without_stage() {
        let mut m = Machine::default();
        let mut a = ptt_run(&mut m, false, JFK);
        assert_eq!(a[1], Action::StartCapture);
        assert!(a.contains(&Action::FinishCapture));
        assert!(a.contains(&Action::Transcribe(vec![0.1; 16])));
        assert!(a.contains(&Action::Paste(JFK.trim().into())));
        a.extend(m.on(Input::Pasted(Ok(None)), false));
        assert!(a.contains(&Action::Publish(Event::Pasted {
            chars: JFK.trim().chars().count(),
            id: 1,
            target: None,
        })));
        assert_eq!(
            states(&a),
            vec![S::Recording, S::Transcribing, S::Pasting, S::Idle]
        );
        assert_eq!(m.state, S::Idle);
    }

    #[test]
    fn text_ready_carries_raw_and_clean() {
        let mut m = Machine::default();
        let a = ptt_run(&mut m, false, " hallo welt");
        let (raw, text, duration, language, id) = ready(&a).unwrap();
        assert_eq!((raw.as_str(), text.as_str()), (" hallo welt", "Hallo welt"));
        assert_eq!(duration, 2000);
        assert_eq!(language.as_deref(), Some("english"));
        assert_eq!(id, 1);
    }

    #[test]
    fn stage_inserts_refining() {
        let mut m = Machine::default();
        let mut a = ptt_run(&mut m, true, JFK);
        assert_eq!(m.state, S::Refining);
        assert!(a.contains(&Action::Refine(JFK.trim().into())));
        a.extend(m.on(Input::Refined("Refined.".into(), vec![]), true));
        assert!(a.contains(&Action::Paste("Refined.".into())));
        let (raw, text, ..) = ready(&a).unwrap();
        assert_eq!((raw.as_str(), text.as_str()), (JFK, "Refined."));
        a.extend(m.on(Input::Pasted(Ok(None)), true));
        assert_eq!(
            states(&a),
            vec![
                S::Recording,
                S::Transcribing,
                S::Refining,
                S::Pasting,
                S::Idle
            ]
        );
    }

    #[test]
    fn stage_flag_is_fixed_at_start() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        m.on(Input::PttUp { at_ms: 1000 }, true);
        m.on(Input::Captured(loud(1)), true);
        m.on(Input::Transcribed(Ok(tr(JFK))), true);
        assert_eq!(m.state, S::Pasting);
    }

    #[test]
    fn short_press_is_cancelled() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 100 }, false);
        let a = m.on(
            Input::PttUp {
                at_ms: 100 + MIN_HOLD_MS - 1,
            },
            false,
        );
        assert!(a.contains(&Action::CancelCapture));
        assert!(a.contains(&Action::Publish(Event::Dropped {
            reason: "too_short".into()
        })));
        assert_eq!(m.state, S::Idle);
    }

    #[test]
    fn toggle_starts_and_stops() {
        let mut m = Machine::default();
        m.on(Input::Toggle { at_ms: 0 }, false);
        assert_eq!(m.state, S::Recording);
        // PTT release does not end a toggle take.
        assert!(m.on(Input::PttUp { at_ms: 500 }, false).is_empty());
        let a = m.on(Input::Toggle { at_ms: 5000 }, false);
        assert!(a.contains(&Action::FinishCapture));
        assert_eq!(m.state, S::Transcribing);
    }

    #[test]
    fn toggle_does_not_end_ptt_take() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        assert!(m.on(Input::Toggle { at_ms: 500 }, false).is_empty());
        assert_eq!(m.state, S::Recording);
    }

    #[test]
    fn presses_while_busy_are_ignored() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        m.on(Input::PttUp { at_ms: 1000 }, false);
        for input in [
            Input::PttDown { at_ms: 1100 },
            Input::Toggle { at_ms: 1200 },
            Input::PttUp { at_ms: 1300 },
        ] {
            assert!(m.on(input, false).is_empty());
        }
        assert_eq!(m.state, S::Transcribing);
    }

    #[test]
    fn release_without_press_is_ignored() {
        let mut m = Machine::default();
        assert!(m.on(Input::PttUp { at_ms: 10 }, false).is_empty());
        assert!(m.on(Input::Pasted(Ok(None)), false).is_empty());
        assert_eq!(m.state, S::Idle);
    }

    #[test]
    fn engine_error_returns_to_idle() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        m.on(Input::PttUp { at_ms: 1000 }, false);
        m.on(Input::Captured(loud(1)), false);
        let a = m.on(Input::Transcribed(Err("no engine".into())), false);
        assert!(a.contains(&Action::Publish(Event::Error {
            stage: "transcription".into(),
            message: "no engine".into()
        })));
        assert_eq!(m.state, S::Idle);
    }

    #[test]
    fn microphone_error_returns_to_idle() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        m.on(Input::CaptureFailed("no mic".into()), false);
        assert_eq!(m.state, S::Idle);
        // Next press works again.
        m.on(Input::PttDown { at_ms: 10 }, false);
        assert_eq!(m.state, S::Recording);
    }

    #[test]
    fn paste_error_returns_to_idle() {
        let mut m = Machine::default();
        ptt_run(&mut m, false, JFK);
        let a = m.on(Input::Pasted(Err("blocked".into())), false);
        assert_eq!(states(&a), vec![S::Idle]);
    }

    #[test]
    fn hallucination_is_dropped_not_pasted() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        m.on(Input::PttUp { at_ms: 600 }, false);
        m.on(Input::Captured(loud(1)), false);
        let a = m.on(Input::Transcribed(Ok(tr(" Thank you."))), false);
        assert!(a.contains(&Action::Publish(Event::Dropped {
            reason: "hallucination".into()
        })));
        assert!(!a.iter().any(|x| matches!(x, Action::Paste(_))));
        assert_eq!(m.state, S::Idle);
    }

    #[test]
    fn silence_is_dropped() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        m.on(Input::PttUp { at_ms: 3000 }, false);
        m.on(
            Input::Captured(Captured {
                samples: vec![0.0; 10],
                peak_rms: 0.0,
                voiced_ms: 0,
            }),
            false,
        );
        let a = m.on(Input::Transcribed(Ok(tr(" Ja."))), false);
        assert!(a.contains(&Action::Publish(Event::Dropped {
            reason: "silence".into()
        })));
    }

    #[test]
    fn cancel_discards_the_take() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        let a = m.on(Input::Cancel, false);
        assert!(a.contains(&Action::CancelCapture));
        assert!(a.contains(&Action::Publish(Event::Dropped {
            reason: "cancelled".into()
        })));
        assert_eq!(m.state, S::Idle);
        // Cancel outside a take does nothing.
        assert!(m.on(Input::Cancel, false).is_empty());
    }

    #[test]
    fn time_limit_ends_any_take() {
        let mut m = Machine::default();
        m.on(Input::Toggle { at_ms: 0 }, false);
        let a = m.on(Input::TimeLimit { at_ms: 300_000 }, false);
        assert!(a.contains(&Action::FinishCapture));
        assert_eq!(m.state, S::Transcribing);
    }

    #[test]
    fn external_take_for_modules() {
        let mut m = Machine::default();
        m.on(Input::ExternalStart { at_ms: 0 }, false);
        assert_eq!(m.state, S::Recording);
        // The PTT key does not end it, the module or the toggle does.
        assert!(m.on(Input::PttUp { at_ms: 900 }, false).is_empty());
        m.on(Input::ExternalStop { at_ms: 1000 }, false);
        assert_eq!(m.state, S::Transcribing);
        // A module cannot end a push-to-talk take.
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        assert!(m.on(Input::ExternalStop { at_ms: 1000 }, false).is_empty());
        assert!(m.on(Input::ExternalStart { at_ms: 1000 }, false).is_empty());
    }

    #[test]
    fn ids_count_up() {
        let mut m = Machine::default();
        for want in 1..=3 {
            let a = ptt_run(&mut m, false, JFK);
            assert_eq!(ready(&a).unwrap().4, want);
            m.on(Input::Pasted(Ok(None)), false);
        }
    }

    #[test]
    fn refused_thread_runs_the_fallback() {
        let ran = std::sync::atomic::AtomicBool::new(false);
        worker_or(
            |_| Err(std::io::Error::other("no threads")),
            "test",
            || panic!("must not run"),
            || ran.store(true, std::sync::atomic::Ordering::SeqCst),
        );
        assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
        let (tx, rx) = channel();
        worker_or(
            |f| {
                f();
                Ok(())
            },
            "test",
            move || tx.send(1).unwrap(),
            || panic!("spawned fine"),
        );
        assert_eq!(rx.recv().unwrap(), 1);
    }

    #[test]
    fn silent_stage_runs_without_refining_state() {
        let mut m = Machine::default();
        let mut a = m.on(Input::PttDown { at_ms: 0 }, StageKind::Silent);
        a.extend(m.on(Input::PttUp { at_ms: 2000 }, StageKind::None));
        a.extend(m.on(Input::Captured(loud(16)), StageKind::None));
        a.extend(m.on(Input::Transcribed(Ok(tr(JFK))), StageKind::None));
        assert!(a.contains(&Action::Refine(JFK.trim().into())));
        assert_eq!(m.state, S::Transcribing);
        a.extend(m.on(Input::Refined("Fixed.".into(), vec![]), StageKind::None));
        assert!(a.contains(&Action::Paste("Fixed.".into())));
        a.extend(m.on(Input::Pasted(Ok(Some(42))), StageKind::None));
        assert_eq!(
            states(&a),
            vec![S::Recording, S::Transcribing, S::Pasting, S::Idle],
            "no Refining for a silent stage"
        );
        assert!(a.contains(&Action::Publish(Event::Pasted {
            chars: 6,
            id: 1,
            target: Some(42)
        })));
    }

    #[test]
    fn refined_without_stage_is_ignored() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        m.on(Input::PttUp { at_ms: 2000 }, false);
        assert!(m.on(Input::Refined("x".into(), vec![]), false).is_empty());
        assert_eq!(m.state, S::Transcribing);
    }

    #[test]
    fn toggle_key_ends_a_module_take() {
        let mut m = Machine::default();
        m.on(Input::ExternalStart { at_ms: 0 }, false);
        let a = m.on(Input::Toggle { at_ms: 1500 }, false);
        assert!(a.contains(&Action::FinishCapture));
        assert_eq!(m.state, S::Transcribing);
    }

    /// Module takes have no key hold: "You" over 3.4 s of rustling was pasted
    /// (wave 3 report). The voiced time decides instead.
    #[test]
    fn module_take_uses_voiced_time_for_short_phrases() {
        let run = |trigger: Input, end: Input, voiced_ms: u64, text: &str| {
            let mut m = Machine::default();
            m.on(trigger, false);
            m.on(end, false);
            m.on(
                Input::Captured(Captured {
                    samples: vec![0.1; 16],
                    peak_rms: 0.2,
                    voiced_ms,
                }),
                false,
            );
            m.on(Input::Transcribed(Ok(tr(text))), false)
        };
        let ext = || {
            (
                Input::ExternalStart { at_ms: 0 },
                Input::ExternalStop { at_ms: 3400 },
            )
        };
        let dropped = |a: &[Action]| {
            a.iter()
                .any(|x| matches!(x, Action::Publish(Event::Dropped { .. })))
        };
        // Rustling: hardly any voiced time.
        let (s, e) = ext();
        assert!(dropped(&run(s, e, 90, " You")));
        // A real short answer is kept even with little voiced time.
        let (s, e) = ext();
        assert!(!dropped(&run(s, e, 300, " Ja.")));
        // A short phrase actually spoken at length stays.
        let (s, e) = ext();
        assert!(!dropped(&run(s, e, 1500, " Thank you.")));
        // Push-to-talk unchanged: a 3.4 s hold keeps "You".
        assert!(!dropped(&run(
            Input::PttDown { at_ms: 0 },
            Input::PttUp { at_ms: 3400 },
            90,
            " You"
        )));
    }

    /// The `dictation_done` of a list of actions; it must be the last
    /// event before `state_changed(idle)`.
    fn done(actions: &[Action]) -> Dictation {
        let events: Vec<&Event> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Publish(e) => Some(e),
                _ => None,
            })
            .collect();
        let n = events.len();
        assert!(n >= 2);
        assert_eq!(
            events[n - 1],
            &Event::StateChanged { state: S::Idle },
            "idle comes last"
        );
        match events[n - 2] {
            Event::DictationDone(d) => (**d).clone(),
            e => panic!("no dictation_done before idle: {e:?}"),
        }
    }

    fn trace(
        module: &'static str,
        outcome: &'static str,
        reason: Option<&str>,
        ms: f64,
    ) -> StageTrace {
        StageTrace {
            module,
            outcome,
            reason: reason.map(str::to_string),
            ms,
            model: (module == "refinement").then(|| "Qwen.gguf".into()),
            output: None,
            detail: None,
            silent: module == "vocab",
        }
    }

    /// A refined dictation with the given stage results, to its paste.
    fn refined_run(final_text: &str, traces: Vec<StageTrace>) -> Dictation {
        let mut m = Machine::default();
        let mut a = ptt_run(&mut m, true, " hallo welt das ist ein test");
        a.extend(m.on(Input::Refined(final_text.into(), traces), true));
        a.extend(m.on(Input::Pasted(Ok(None)), true));
        done(&a)
    }

    #[test]
    fn protocol_unchanged_text() {
        let d = refined_run(
            "Hallo welt das ist ein test",
            vec![trace("refinement", "unchanged", None, 310.4)],
        );
        assert_eq!(d.outcome, "pasted");
        assert_eq!(d.id, Some(1));
        assert_eq!(d.raw.as_deref(), Some(" hallo welt das ist ein test"));
        assert_eq!(d.cleaned.as_deref(), Some("Hallo welt das ist ein test"));
        assert_eq!(d.text, d.cleaned);
        assert_eq!(d.take_ms, 2000);
        assert_eq!(d.transcribe_ms, Some(120));
        assert_eq!(d.refine_ms, Some(310));
        assert_eq!(d.whisper_model.as_deref(), Some("ggml-test.bin"));
        assert_eq!(d.language.as_deref(), Some("english"));
        assert_eq!(d.stages[0].model.as_deref(), Some("Qwen.gguf"));
        assert!(d.at_ms > 0);
        assert_eq!((d.stats.dictations, d.stats.pasted), (1, 1));
        assert_eq!(d.stats.avg_refine_ms, Some(310));
    }

    #[test]
    fn protocol_changed_text() {
        let d = refined_run(
            "Hallo Welt, das ist ein Test.",
            vec![
                trace("vocab", "unchanged", None, 0.2),
                trace("refinement", "changed", None, 480.0),
            ],
        );
        assert_eq!(d.text.as_deref(), Some("Hallo Welt, das ist ein Test."));
        assert_ne!(d.text, d.cleaned);
        assert_eq!(
            d.stages.iter().map(|t| t.outcome).collect::<Vec<_>>(),
            vec!["unchanged", "changed"]
        );
        assert_eq!(
            d.refine_ms,
            Some(480),
            "the quick vocabulary stage does not count"
        );
    }

    #[test]
    fn protocol_guard_rejected_and_timeout_keep_the_cleaned_text() {
        let d = refined_run(
            "Hallo welt das ist ein test",
            vec![trace("refinement", "rejected", Some("translated"), 520.0)],
        );
        assert_eq!(d.outcome, "pasted");
        assert_eq!(d.text, d.cleaned);
        assert_eq!(d.stages[0].reason.as_deref(), Some("translated"));
        let d = refined_run(
            "Hallo welt das ist ein test",
            vec![trace("refinement", "timeout", None, 2500.0)],
        );
        assert_eq!(d.stages[0].outcome, "timeout");
        assert_eq!(d.refine_ms, Some(2500), "the wait counts");
        let d = refined_run(
            "Hallo welt das ist ein test",
            vec![trace("refinement", "skipped", Some("text too short"), 0.0)],
        );
        assert_eq!(d.refine_ms, None, "nothing ran");
    }

    #[test]
    fn protocol_cancel_by_esc() {
        let mut m = Machine::default();
        let mut a = m.on(Input::PttDown { at_ms: 0 }, true);
        a.extend(m.on(Input::Cancel, true));
        let d = done(&a);
        assert_eq!((d.outcome, d.reason.as_deref()), ("cancelled", None));
        assert_eq!(
            (d.id, d.raw.as_deref(), d.transcribe_ms),
            (None, None, None)
        );
        assert_eq!(d.stats.cancelled, 1);
    }

    #[test]
    fn protocol_dropped_as_silence_keeps_what_whisper_said() {
        let mut m = Machine::default();
        let mut a = m.on(Input::PttDown { at_ms: 0 }, false);
        a.extend(m.on(Input::PttUp { at_ms: 3000 }, false));
        a.extend(m.on(
            Input::Captured(Captured {
                samples: vec![0.0; 10],
                peak_rms: 0.0,
                voiced_ms: 0,
            }),
            false,
        ));
        a.extend(m.on(Input::Transcribed(Ok(tr(" Ja."))), false));
        let d = done(&a);
        assert_eq!(
            (d.outcome, d.reason.as_deref()),
            ("dropped", Some("silence"))
        );
        assert_eq!(d.raw.as_deref(), Some(" Ja."));
        assert_eq!((d.id, d.text.as_deref()), (None, None));
        assert_eq!(d.transcribe_ms, Some(120));
        // Too short: nothing transcribed.
        let mut m = Machine::default();
        let mut a = m.on(Input::PttDown { at_ms: 0 }, false);
        a.extend(m.on(Input::PttUp { at_ms: 100 }, false));
        let d = done(&a);
        assert_eq!(
            (d.outcome, d.reason.as_deref()),
            ("dropped", Some("too_short"))
        );
    }

    #[test]
    fn protocol_counts_engine_restarts() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        m.on(Input::PttUp { at_ms: 2000 }, false);
        m.on(Input::Captured(loud(16)), false);
        m.on(Input::EngineRestarted, false);
        let mut a = m.on(Input::Transcribed(Ok(tr(JFK))), false);
        a.extend(m.on(Input::Pasted(Ok(None)), false));
        let d = done(&a);
        assert_eq!((d.outcome, d.engine_restarts), ("pasted", 1));
        assert_eq!(d.stats.engine_restarts, 1);
        // A restart that did not help: failed, still counted.
        m.on(Input::PttDown { at_ms: 3000 }, false);
        m.on(Input::PttUp { at_ms: 5000 }, false);
        m.on(Input::Captured(loud(16)), false);
        m.on(Input::EngineRestarted, false);
        let d = done(&m.on(Input::Transcribed(Err("engine gone".into())), false));
        assert_eq!((d.outcome, d.engine_restarts), ("failed", 1));
        assert_eq!(d.stats.engine_restarts, 2);
        // Outside a transcription it means nothing.
        assert!(m.on(Input::EngineRestarted, false).is_empty());
    }

    #[test]
    fn protocol_failure_names_the_stage_and_counts() {
        let mut m = Machine::default();
        m.on(Input::PttDown { at_ms: 0 }, false);
        m.on(Input::PttUp { at_ms: 1000 }, false);
        m.on(Input::Captured(loud(1)), false);
        let d = done(&m.on(Input::Transcribed(Err("no engine".into())), false));
        assert_eq!(d.outcome, "failed");
        assert_eq!(d.reason.as_deref(), Some("transcription: no engine"));
        // Next take: counters go on, the take fields start empty.
        let mut a = ptt_run(&mut m, false, JFK);
        a.extend(m.on(Input::Pasted(Ok(None)), false));
        let d = done(&a);
        assert_eq!(
            (d.stats.dictations, d.stats.failed, d.stats.pasted),
            (2, 1, 1)
        );
        assert_eq!(d.reason, None);
        let v = serde_json::to_value(Event::DictationDone(Box::new(d))).unwrap();
        assert_eq!(v["type"], "dictation_done");
        assert_eq!(v["outcome"], "pasted");
        assert_eq!(v["stats"]["avg_transcribe_ms"], 120);
    }

    #[test]
    fn many_dictations_in_a_row() {
        let mut m = Machine::default();
        for i in 0..50 {
            ptt_run(&mut m, i % 2 == 0, JFK);
            if i % 2 == 0 {
                m.on(Input::Refined("x y z".into(), vec![]), true);
            }
            m.on(Input::Pasted(Ok(None)), false);
            assert_eq!(m.state, S::Idle, "round {i}");
        }
    }
}
