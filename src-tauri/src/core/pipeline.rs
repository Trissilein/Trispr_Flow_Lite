//! The dictation state machine:
//! Idle -> Recording -> Transcribing -> [Refining] -> Pasting -> Idle.
//! `Machine` is pure (inputs in, actions out). `Pipeline` runs it on one
//! thread that blocks on a channel; slow actions run on short-lived workers
//! that report back as inputs, also when the worker cannot be spawned.

use crate::core::audio::{Capture, Captured};
use crate::core::cleanup::{self, AudioInfo};
use crate::core::dictation::{Dictation, RunningStats, StageTrace, Stats};
use crate::core::engine::{Engine, Transcript, RETRY_TEMPERATURE};
use crate::core::events::{Event, EventBus};
use crate::core::paste::Delivery;
use crate::core::settings::SettingsStore;
use crate::core::{spawn, spawn_or_log, Lock};
use serde::Serialize;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Presses shorter than this are accidents and are ignored.
pub const MIN_HOLD_MS: u64 = 250;
pub const LIMIT_NOTE: &str =
    "Time limit reached — the take was pasted. Start a new take to continue.";
/// After a take whose repeated words had to be cut (the overlay shows it shorter).
pub const REPEAT_NOTE: &str = "Repeated words cut. Part of the recording may be missing.";

/// The take that was refused because the speech engine or its model is not there; the overlay shows it as the
/// one-line "Speech engine missing. Click to set up." and the click opens the settings (stage `engine`).
pub const ENGINE_MISSING: &str = "Speech engine missing. Click to set up.";

/// What the repeated-words guard did to a take (trace module `repeats`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeats {
    /// The text looped; a second, hotter try came back clean.
    Retried,
    /// It looped again; the repeats were cut and the speech after them is probably lost.
    Cut,
}

/// Whisper can loop inside its 30 s windows and never leave. A loop in `first`
/// gets one more try (`retry`); a loop that stays is cut to one occurrence,
/// from the longer of the two texts. A failed retry keeps `first`: the guard
/// never loses the take.
pub fn guard_loops(
    first: Transcript,
    retry: impl FnOnce() -> Result<Transcript, String>,
) -> (Transcript, Option<Repeats>) {
    if !cleanup::has_loop(&first.text) {
        return (first, None);
    }
    let second = retry().ok();
    let ms = first.ms + second.as_ref().map_or(0, |t| t.ms);
    let second = match second {
        Some(t) if !cleanup::has_loop(&t.text) => {
            return (Transcript { ms, ..t }, Some(Repeats::Retried));
        }
        other => other,
    };
    let cut = |t: Transcript| Transcript {
        text: cleanup::cut_loops(&t.text).unwrap_or_else(|| t.text.clone()),
        ms,
        ..t
    };
    let (a, b) = (cut(first), second.map(cut));
    let best = match b {
        Some(b) if b.text.len() > a.text.len() => b,
        _ => a,
    };
    (best, Some(Repeats::Cut))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineState {
    #[default]
    Idle,
    Recording,
    Transcribing,
    Refining,
    Pasting,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trigger {
    #[default]
    Ptt,
    Toggle,
    /// Started by a module (VAD) through `Pipeline::start_take`.
    External,
}

/// The `u64` of key and limit inputs is `Pipeline::now_ms`.
#[derive(Debug)]
pub enum Input {
    PttDown(u64),
    PttUp(u64),
    Toggle(u64),
    /// A module starts or ends a take (`Pipeline::start_take`, `stop_take`).
    ExternalStart(u64),
    ExternalStop(u64),
    /// Esc, or `Pipeline::cancel_take`: discard the running take.
    Cancel,
    /// The take reached `max_take_s`.
    TimeLimit(u64),
    /// `SILENT_END` of quiet after speech (`Quiet`); ends a push-to-talk take whose release was not seen.
    Silent(u64),
    CaptureFailed(String),
    /// The engine (or its model) is not there: the take never records.
    EngineMissing,
    Captured(Captured),
    Transcribed(Result<Transcript, String>),
    /// The engine was restarted for this dictation (it failed or had ended).
    EngineRestarted,
    /// The repeated-words guard changed the text; sent before `Transcribed`.
    Repeats(Repeats),
    /// The text after all stages, and what each stage did.
    Refined(String, Vec<StageTrace>),
    /// What the paste did: sent to a window, or held (no text field).
    Pasted(Result<Delivery, String>),
}

/// How the text stages of one dictation run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StageKind {
    /// No stage: straight to Pasting.
    #[default]
    None,
    /// Only quick stages (vocabulary): they run, the state stays Transcribing.
    Silent,
    /// At least one stage takes noticeable time (refinement): state Refining.
    Visible,
}

impl StageKind {
    /// Fixed when a take starts.
    pub fn of(stages: &dyn TextStages) -> Self {
        if stages.visible_stage() {
            StageKind::Visible
        } else if stages.has_stage() {
            StageKind::Silent
        } else {
            StageKind::None
        }
    }
}

/// The paste step; `paste::paste` in the app, a recorder in the self-test.
pub type PasteFn = Arc<dyn Fn(&str) -> Result<Delivery, String> + Send + Sync>;

#[derive(Debug, PartialEq)]
pub enum Action {
    StartCapture,
    FinishCapture,
    CancelCapture,
    Transcribe(Vec<f32>),
    Refine(String),
    Paste(String),
    Publish(Event),
    /// A short system sound: the time limit ended the take.
    LimitCue,
}

/// What the enabled modules offer the pipeline (the `Registry`); core does
/// not know which module answers. Defaults: nothing.
pub trait TextStages: Send + Sync {
    /// An enabled module will transform the text.
    fn has_stage(&self) -> bool {
        false
    }
    /// One of those stages takes noticeable time (state Refining).
    fn visible_stage(&self) -> bool {
        self.has_stage()
    }
    /// Run all stages and say what each did; a failed or late stage keeps its input.
    fn run_traced(&self, text: &str) -> (String, Vec<StageTrace>) {
        (text.to_string(), Vec::new())
    }
    /// Whisper's prompt (vocabulary), joined from enabled modules.
    fn engine_prompt(&self) -> Option<String> {
        None
    }
    /// A path an enabled module provides for `key`.
    fn resolve_path(&self, _key: &str) -> Option<std::path::PathBuf> {
        None
    }
    /// The transcript of the take in `samples`, made ahead while it ran; `None`: transcribe it now.
    fn take_transcript(&self, _samples: &[f32]) -> Option<Transcript> {
        None
    }
    /// The text so far of a running take, for stages that can work ahead. Returns at once.
    fn prepare(&self, _text_so_far: &str) {}
}

#[derive(Debug, Default)]
pub struct Machine {
    pub state: PipelineState,
    trigger: Trigger,
    pressed_at: u64,
    peak_rms: f32,
    voiced_ms: u64,
    id: u64,
    stage: StageKind,
    /// The protocol of the running take, sent as `dictation_done` at its end.
    take: Dictation,
    stats: RunningStats,
    /// The time limit ended the running take: cue now, note after the paste.
    limited: bool,
    /// Repeated words were cut from the running take: note after the paste.
    cut: bool,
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
        let stage = stages.into();
        use PipelineState as S;
        use Trigger as T;
        let mut out = Vec::new();
        let o = &mut out;
        match (self.state, input) {
            (S::Idle, Input::PttDown(t)) => self.begin(T::Ptt, t, stage, o),
            (S::Idle, Input::Toggle(t)) => self.begin(T::Toggle, t, stage, o),
            (S::Idle, Input::ExternalStart(t)) => self.begin(T::External, t, stage, o),
            (S::Recording, Input::PttUp(t)) if self.trigger == T::Ptt => self.end(t, o),
            // The release was never seen (a game or another program hides it): speech, then silence, ends it.
            (S::Recording, Input::Silent(t)) if self.trigger == T::Ptt => {
                log::info!("pipeline: push-to-talk take ended by silence, no key release seen");
                self.end(t, o)
            }
            // The toggle key also ends a take a module started (hands-free).
            (S::Recording, Input::Toggle(t) | Input::ExternalStop(t)) if self.trigger != T::Ptt => {
                self.end(t, o)
            }
            (S::Recording, Input::TimeLimit(t)) => {
                log::info!("pipeline: take reached the time limit");
                self.limited = true;
                o.push(Action::LimitCue);
                self.end(t, o)
            }
            (S::Recording, Input::Cancel) => {
                o.push(Action::CancelCapture);
                o.push(Action::Publish(Event::Dropped {
                    reason: "cancelled".into(),
                }));
                self.finish("cancelled", None, o);
            }
            (S::Recording | S::Transcribing, Input::CaptureFailed(m)) => {
                self.fail("microphone", m, o)
            }
            (S::Recording, Input::EngineMissing) => self.fail("engine", ENGINE_MISSING.into(), o),
            (S::Transcribing, Input::Captured(c)) => {
                self.peak_rms = c.peak_rms;
                self.voiced_ms = c.voiced_ms;
                o.push(Action::Transcribe(c.samples));
            }
            (S::Transcribing, Input::EngineRestarted) => self.take.engine_restarts += 1,
            (S::Transcribing, Input::Repeats(g)) => {
                self.cut = g == Repeats::Cut;
                self.take.stages.push(StageTrace {
                    module: "repeats",
                    outcome: "changed",
                    reason: Some(match g {
                        Repeats::Retried => "repeated words, the second try was clean".into(),
                        Repeats::Cut => {
                            "repeated words cut, part of the recording may be missing".into()
                        }
                    }),
                    ..StageTrace::default()
                });
            }
            (S::Transcribing, Input::Transcribed(Err(m))) => self.fail("transcription", m, o),
            (S::Transcribing, Input::Transcribed(Ok(t))) => {
                let text = cleanup::clean(&t.text);
                // A module's take has no key hold: its length is the
                // detector's, so short-take rules use the voiced time.
                let held_ms = match self.trigger {
                    T::External => self.voiced_ms,
                    _ => self.take.take_ms,
                };
                let peak_rms = self.peak_rms;
                self.take.language = t.language;
                self.take.transcribe_ms = Some(t.ms);
                self.take.whisper_model = t.model;
                self.take.raw = Some(t.text);
                self.take.cleaned = Some(text.clone());
                if let Some(reason) = cleanup::drop_reason(&text, AudioInfo { held_ms, peak_rms }) {
                    self.drop_take(reason, o);
                } else if self.stage != StageKind::None {
                    if self.stage == StageKind::Visible {
                        self.go(S::Refining, o);
                    }
                    o.push(Action::Refine(text));
                } else {
                    self.deliver(text, o);
                }
            }
            (S::Refining | S::Transcribing, Input::Refined(text, traces))
                if self.stage != StageKind::None =>
            {
                // Refinement time: stages that ran and take noticeable time.
                let ran = traces
                    .iter()
                    .filter(|t| !t.silent && t.outcome != "skipped");
                let ms: Vec<f64> = ran.map(|t| t.ms).collect();
                self.take.refine_ms =
                    (!ms.is_empty()).then(|| ms.iter().sum::<f64>().round() as u64);
                self.take.stages.extend(traces);
                self.deliver(text, o);
            }
            // Nothing was sent: the take ends "held"; the text waits (`Pipeline::last_text`). The hotkey that
            // pastes it is filled in where the event is published.
            (S::Pasting, Input::Pasted(Ok(Delivery::Held))) => {
                o.push(Action::Publish(Event::PasteHeld {
                    hotkey: String::new(),
                }));
                self.finish("held", None, o)
            }
            (S::Pasting, Input::Pasted(Ok(Delivery::Pasted(target)))) => {
                o.push(Action::Publish(Event::Pasted { target }));
                if self.limited {
                    // After `pasted`, which clears the header's last error. The
                    // overlay flashes it once idle, the header and tray keep it.
                    o.push(Action::Publish(Event::Error {
                        stage: "recording".into(),
                        message: LIMIT_NOTE.into(),
                    }));
                }
                if self.cut {
                    o.push(Action::Publish(Event::Error {
                        stage: "transcription".into(),
                        message: REPEAT_NOTE.into(),
                    }));
                }
                self.finish("pasted", None, o)
            }
            (S::Pasting, Input::Pasted(Err(msg))) => self.fail("paste", msg, o),
            // Never the input itself: it carries dictated text and audio.
            _ => log::debug!("pipeline: ignored input in {:?}", self.state),
        }
        out
    }

    fn begin(&mut self, trigger: Trigger, at_ms: u64, stage: StageKind, out: &mut Vec<Action>) {
        self.trigger = trigger;
        self.pressed_at = at_ms;
        self.stage = stage;
        self.limited = false;
        self.cut = false;
        self.take = Dictation {
            at_ms: crate::core::unix_ms(),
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
        self.id += 1;
        self.take.id = Some(self.id);
        self.take.text = Some(text.clone());
        out.push(Action::Publish(Event::TextReady {
            text: text.clone(),
            duration_ms: self.take.take_ms,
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
    /// The last `dictation_done` without its texts, for `get_status`: a window opened later draws the same header.
    last: Arc<Mutex<Option<Dictation>>>,
    /// The text of the last dictation, for "paste last dictation". Memory only, never written.
    last_text: Arc<Mutex<Option<String>>>,
    bus: Arc<EventBus>,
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
        let last = Arc::new(Mutex::new(None));
        let last_text = Arc::new(Mutex::new(None));
        let pipeline = Arc::new(Self {
            tx: Mutex::new(tx.clone()),
            state: state.clone(),
            stats: stats.clone(),
            last: last.clone(),
            last_text: last_text.clone(),
            bus: deps.bus.clone(),
            epoch: Instant::now(),
        });
        let epoch = pipeline.epoch;
        spawn_or_log("pipeline", move || {
            let mut machine = Machine::default();
            while let Ok(input) = rx.recv() {
                let with_stage = match machine.state {
                    PipelineState::Idle => StageKind::of(&*deps.stages),
                    _ => StageKind::None,
                };
                for action in machine.on(input, with_stage) {
                    if let Action::Publish(Event::DictationDone(d)) = &action {
                        *stats.locked() = d.stats.clone();
                        *last.locked() = Some(d.without_texts());
                    }
                    if let Action::Publish(Event::TextReady { text, .. }) = &action {
                        *last_text.locked() = Some(text.clone());
                    }
                    execute(action, &deps, &tx, &state, epoch);
                }
            }
        });
        pipeline
    }

    pub fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    pub fn send(&self, input: Input) {
        let _ = self.tx.locked().send(input);
    }

    pub fn state(&self) -> PipelineState {
        *self.state.locked()
    }

    /// Counters and running averages of this app run.
    pub fn stats(&self) -> Stats {
        self.stats.locked().clone()
    }

    pub fn last(&self) -> Option<Dictation> {
        self.last.locked().clone()
    }

    pub fn last_text(&self) -> Option<String> {
        self.last_text.locked().clone()
    }

    /// "Paste last dictation": the last text where the focus is now, without asking what has it (the user
    /// said where). Only between takes.
    pub fn paste_last(&self) {
        let Some(text) = self
            .last_text()
            .filter(|_| self.state() == PipelineState::Idle)
        else {
            return;
        };
        let bus = self.bus.clone();
        spawn_or_log("paste-last", move || paste_here(&bus, &text));
    }

    /// For modules (VAD): like the toggle key; ignored unless idle.
    pub fn start_take(&self) {
        self.send(Input::ExternalStart(self.now_ms()));
    }

    /// End a take started by `start_take` or the toggle key (never push-to-talk).
    pub fn stop_take(&self) {
        self.send(Input::ExternalStop(self.now_ms()));
    }

    /// Discard the running take (also bound to Esc while recording).
    pub fn cancel_take(&self) {
        self.send(Input::Cancel);
    }
}

/// Paste `text` where the focus is and announce it like the paste of a dictation (`pasted`, or `error`).
/// `Pasted` carries the window; the vocabulary learning watches it.
pub fn paste_here(bus: &EventBus, text: &str) {
    match crate::core::paste::paste_now(text) {
        Ok(target) => bus.publish(Event::Pasted { target }),
        Err(message) => bus.publish(Event::Error {
            stage: "paste".into(),
            message,
        }),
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
    move |f| spawn(name, f)
}

fn worker(name: &str, tx: &Sender<Input>, f: impl FnOnce() + Send + 'static, fail: Input) {
    worker_or(os_spawn(name), name, f, || {
        let _ = tx.send(fail);
    });
}

/// Level meter (40 a second: the overlay animates between them) and time
/// limit of take `take`. Ends with the take, or when a newer one began: it
/// must not inherit the old loop's start time.
fn level_loop(
    capture: &Capture,
    bus: &EventBus,
    st: &Mutex<PipelineState>,
    tx: &Sender<Input>,
    epoch: Instant,
    limit: Duration,
    take: u64,
) {
    let started = Instant::now();
    let (mut quiet, mut told) = (Quiet::default(), false);
    while *st.locked() == PipelineState::Recording && capture.is_take(take) {
        if started.elapsed() >= limit {
            let _ = tx.send(Input::TimeLimit(epoch.elapsed().as_millis() as u64));
            return;
        }
        let rms = capture.level();
        bus.publish(Event::Level { rms });
        let end = if crate::core::hotkey::release_blind() {
            BLIND_END
        } else {
            SILENT_END
        };
        if !told && quiet.hear(rms, Instant::now(), end) {
            told = true;
            let _ = tx.send(Input::Silent(epoch.elapsed().as_millis() as u64));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Quiet after speech: the safety net for a push-to-talk release nobody saw. Only a level above `VOICED` counts
/// as speech; a mic too quiet for that never triggers it (today's behaviour).
const VOICED: f32 = 0.02;
const SILENT_END: Duration = Duration::from_secs(4);
/// When the key release is known to be invisible (the library "released" at once, as in WoW) silence is the only end.
const BLIND_END: Duration = Duration::from_millis(1500);

#[derive(Default)]
struct Quiet {
    spoke: bool,
    last_voiced: Option<Instant>,
}

impl Quiet {
    /// True once `end` has passed since the last voiced level, after some speech.
    fn hear(&mut self, rms: f32, now: Instant, end: Duration) -> bool {
        if rms >= VOICED {
            self.spoke = true;
            self.last_voiced = Some(now);
        }
        self.spoke
            && self
                .last_voiced
                .is_some_and(|t| now.duration_since(t) >= end)
    }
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
            // Nothing is recorded for an engine that is not there: the take would end in an error anyway.
            if let Some(why) = d.engine.missing(&d.settings.get()) {
                log::warn!("pipeline: take refused: {why}");
                let _ = tx.send(Input::EngineMissing);
                return;
            }
            let take = match d.capture.start() {
                Ok(n) => n,
                Err(e) => {
                    let _ = tx.send(Input::CaptureFailed(e));
                    return;
                }
            };
            let settings = d.settings.get();
            let limit = Duration::from_secs(settings.max_take_s as u64);
            d.engine.warm_async(settings);
            // Level meter and time limit, only while recording.
            let (capture, bus, st, tx2) =
                (d.capture.clone(), d.bus.clone(), state.clone(), tx.clone());
            let level = move || level_loop(&capture, &bus, &st, &tx2, epoch, limit, take);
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
        Action::LimitCue => crate::core::platform::limit_cue(),
        Action::Transcribe(samples) => {
            let (engine, tx2, settings) = (d.engine.clone(), tx.clone(), d.settings.get());
            let prompt = d.stages.engine_prompt();
            let stages = d.stages.clone();
            let f = move || {
                // A module may have transcribed the take while it ran.
                if let Some(t) = stages.take_transcript(&samples) {
                    let _ = tx2.send(Input::Transcribed(Ok(t)));
                    return;
                }
                let restarted = || {
                    let _ = tx2.send(Input::EngineRestarted);
                };
                let r = engine
                    .transcribe_with(&settings, &samples, prompt.as_deref(), &restarted)
                    .map(|first| {
                        let retry = || {
                            let p = prompt.as_deref();
                            engine.transcribe_at(
                                &settings,
                                &samples,
                                p,
                                RETRY_TEMPERATURE,
                                &restarted,
                            )
                        };
                        let (text, guard) = guard_loops(first, retry);
                        if let Some(g) = guard {
                            let _ = tx2.send(Input::Repeats(g));
                        }
                        text
                    });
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
        Action::Publish(Event::PasteHeld { .. }) => d.bus.publish(Event::PasteHeld {
            hotkey: d.settings.get().hotkey_paste_last,
        }),
        Action::Publish(event) => {
            if let Event::StateChanged { state: s } = &event {
                *state.locked() = *s;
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

    /// Tests say `true` for a visible stage, `false` for none.
    impl From<bool> for StageKind {
        fn from(visible: bool) -> Self {
            if visible {
                StageKind::Visible
            } else {
                StageKind::None
            }
        }
    }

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

    /// (text, duration_ms) of the TextReady event, if any.
    fn ready(actions: &[Action]) -> Option<(String, u64)> {
        actions.iter().find_map(|a| match a {
            Action::Publish(Event::TextReady { text, duration_ms }) => {
                Some((text.clone(), *duration_ms))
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
        let mut all = m.on(Input::PttDown(0), stage);
        all.extend(m.on(Input::PttUp(2000), stage));
        all.extend(m.on(Input::Captured(loud(16)), stage));
        all.extend(m.on(Input::Transcribed(Ok(tr(text))), stage));
        all
    }

    /// A loop of an earlier take must neither publish levels for the new
    /// one nor end it by its own, older time limit.
    #[test]
    fn the_level_loop_belongs_to_its_take() {
        use crate::core::audio::AudioConfig;
        use crate::core::settings::MicMode;
        let (cap, _fed) = Capture::spawn_fed(
            AudioConfig {
                mode: MicMode::AlwaysOpen,
                device: None,
                preroll_ms: 0,
            },
            Vec::new(),
            16_000,
        );
        let (bus, st) = (EventBus::default(), Mutex::new(S::Recording));
        let (tx, rx) = channel();
        let (old, new) = (cap.start().unwrap(), cap.start().unwrap());
        let run = |take| level_loop(&cap, &bus, &st, &tx, Instant::now(), Duration::ZERO, take);
        run(old);
        assert!(
            rx.try_recv().is_err(),
            "the old take's loop ended the new take"
        );
        run(new);
        assert!(matches!(rx.try_recv(), Ok(Input::TimeLimit(_))));
    }

    #[test]
    fn ptt_happy_path_without_stage() {
        let mut m = Machine::default();
        let mut a = ptt_run(&mut m, false, JFK);
        assert_eq!(a[1], Action::StartCapture);
        assert!(a.contains(&Action::FinishCapture));
        assert!(a.contains(&Action::Transcribe(vec![0.1; 16])));
        assert!(a.contains(&Action::Paste(JFK.trim().into())));
        a.extend(m.on(Input::Pasted(Ok(Delivery::Pasted(None))), false));
        assert!(a.contains(&Action::Publish(Event::Pasted { target: None })));
        assert_eq!(
            states(&a),
            vec![S::Recording, S::Transcribing, S::Pasting, S::Idle]
        );
        assert_eq!(m.state, S::Idle);
    }

    #[test]
    fn text_ready_carries_the_clean_text() {
        let mut m = Machine::default();
        let a = ptt_run(&mut m, false, " hallo welt");
        assert_eq!(ready(&a), Some(("Hallo welt".into(), 2000)));
    }

    #[test]
    fn stage_inserts_refining() {
        let mut m = Machine::default();
        let mut a = ptt_run(&mut m, true, JFK);
        assert_eq!(m.state, S::Refining);
        assert!(a.contains(&Action::Refine(JFK.trim().into())));
        a.extend(m.on(Input::Refined("Refined.".into(), vec![]), true));
        assert!(a.contains(&Action::Paste("Refined.".into())));
        assert_eq!(ready(&a).unwrap().0, "Refined.");
        a.extend(m.on(Input::Pasted(Ok(Delivery::Pasted(None))), true));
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
        m.on(Input::PttDown(0), false);
        m.on(Input::PttUp(1000), true);
        m.on(Input::Captured(loud(1)), true);
        m.on(Input::Transcribed(Ok(tr(JFK))), true);
        assert_eq!(m.state, S::Pasting);
    }

    #[test]
    fn short_press_is_cancelled() {
        let mut m = Machine::default();
        m.on(Input::PttDown(100), false);
        let a = m.on(Input::PttUp(100 + MIN_HOLD_MS - 1), false);
        assert!(a.contains(&Action::CancelCapture));
        assert!(a.contains(&Action::Publish(Event::Dropped {
            reason: "too_short".into()
        })));
        assert_eq!(m.state, S::Idle);
    }

    #[test]
    fn toggle_starts_and_stops() {
        let mut m = Machine::default();
        m.on(Input::Toggle(0), false);
        assert_eq!(m.state, S::Recording);
        // PTT release does not end a toggle take.
        assert!(m.on(Input::PttUp(500), false).is_empty());
        let a = m.on(Input::Toggle(5000), false);
        assert!(a.contains(&Action::FinishCapture));
        assert_eq!(m.state, S::Transcribing);
        assert!(!a.contains(&Action::LimitCue));
    }

    /// Plays the real sound: run by hand only (`cargo test -- --ignored limit_cue`).
    #[test]
    #[ignore]
    fn limit_cue_plays() {
        crate::core::platform::limit_cue();
        std::thread::sleep(Duration::from_millis(600));
    }

    #[test]
    fn toggle_does_not_end_ptt_take() {
        let mut m = Machine::default();
        m.on(Input::PttDown(0), false);
        assert!(m.on(Input::Toggle(500), false).is_empty());
        assert_eq!(m.state, S::Recording);
    }

    #[test]
    fn silence_ends_a_ptt_take_but_not_a_toggle_take() {
        let mut m = Machine::default();
        m.on(Input::PttDown(0), false);
        let a = m.on(Input::Silent(6000), false);
        assert!(a.contains(&Action::FinishCapture));
        assert_eq!(m.state, S::Transcribing);
        let mut t = Machine::default();
        t.on(Input::Toggle(0), false);
        assert!(t.on(Input::Silent(6000), false).is_empty());
        assert_eq!(t.state, S::Recording);
    }

    #[test]
    fn quiet_needs_speech_first_and_then_four_seconds() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut q = Quiet::default();
        assert!(
            !q.hear(0.001, at(0), SILENT_END),
            "silence before any speech never ends it"
        );
        assert!(
            !q.hear(0.001, at(10), SILENT_END),
            "a mic too quiet to count as speech"
        );
        assert!(!q.hear(0.2, at(11), SILENT_END), "speech");
        assert!(!q.hear(0.001, at(14), SILENT_END), "3 s of quiet");
        assert!(
            q.hear(0.001, at(15), SILENT_END),
            "4 s of quiet after the speech"
        );
        let mut p = Quiet::default();
        p.hear(0.2, at(0), SILENT_END);
        assert!(!p.hear(0.001, at(3), SILENT_END));
        assert!(
            !p.hear(0.2, at(3), SILENT_END),
            "speech again restarts the count"
        );
        assert!(!p.hear(0.001, at(6), SILENT_END));
        let mut b = Quiet::default();
        b.hear(0.2, at(0), BLIND_END);
        assert!(!b.hear(0.001, at(1), BLIND_END), "1 s is not enough");
        assert!(
            b.hear(0.001, at(2), BLIND_END),
            "a release known to be invisible waits 1.5 s"
        );
    }

    #[test]
    fn presses_while_busy_are_ignored() {
        let mut m = Machine::default();
        m.on(Input::PttDown(0), false);
        m.on(Input::PttUp(1000), false);
        for input in [
            Input::PttDown(1100),
            Input::Toggle(1200),
            Input::PttUp(1300),
        ] {
            assert!(m.on(input, false).is_empty());
        }
        assert_eq!(m.state, S::Transcribing);
    }

    #[test]
    fn release_without_press_is_ignored() {
        let mut m = Machine::default();
        assert!(m.on(Input::PttUp(10), false).is_empty());
        assert!(m
            .on(Input::Pasted(Ok(Delivery::Pasted(None))), false)
            .is_empty());
        assert_eq!(m.state, S::Idle);
    }

    #[test]
    fn engine_error_returns_to_idle() {
        let mut m = Machine::default();
        m.on(Input::PttDown(0), false);
        m.on(Input::PttUp(1000), false);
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
        m.on(Input::PttDown(0), false);
        m.on(Input::CaptureFailed("no mic".into()), false);
        assert_eq!(m.state, S::Idle);
        // Next press works again.
        m.on(Input::PttDown(10), false);
        assert_eq!(m.state, S::Recording);
    }

    #[test]
    fn a_missing_engine_ends_the_take_with_its_own_error() {
        let mut m = Machine::default();
        m.on(Input::PttDown(0), false);
        let a = m.on(Input::EngineMissing, false);
        assert!(a.contains(&Action::Publish(Event::Error {
            stage: "engine".into(),
            message: ENGINE_MISSING.into()
        })));
        assert_eq!(m.state, S::Idle);
        m.on(Input::PttDown(10), false);
        assert_eq!(m.state, S::Recording, "the next press starts again");
    }

    #[test]
    fn a_transcript_made_ahead_replaces_the_engine_request() {
        use crate::core::audio::{AudioConfig, Capture};
        use crate::core::settings::{MicMode, Settings};
        struct Ready;
        impl TextStages for Ready {
            fn take_transcript(&self, samples: &[f32]) -> Option<Transcript> {
                Some(tr(&format!("{} samples", samples.len())))
            }
        }
        let capture = Capture::spawn(AudioConfig {
            mode: MicMode::PushToTalk,
            device: None,
            preroll_ms: 0,
        });
        let bus = Arc::new(EventBus::default());
        let deps = Deps {
            capture,
            // Never asked: it is not running and has no files.
            engine: Engine::new(bus.clone(), std::env::temp_dir()),
            settings: Arc::new(SettingsStore::in_memory(Settings::default())),
            bus,
            stages: Arc::new(Ready),
            paste: Arc::new(|_| Ok(Delivery::Held)),
        };
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(S::Transcribing));
        let action = Action::Transcribe(vec![0.0; 32]);
        execute(action, &deps, &tx, &state, Instant::now());
        match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            Input::Transcribed(Ok(t)) => assert_eq!(t.text, "32 samples"),
            other => panic!("{other:?}"),
        }
    }

    /// Without the speech engine a key press records nothing: no capture, no level meter, the one error the
    /// overlay turns into "Click to set up", and back to idle.
    #[cfg(not(feature = "dev-paths"))]
    #[test]
    fn a_take_without_an_engine_is_refused_before_it_records() {
        use crate::core::audio::{AudioConfig, Capture};
        use crate::core::settings::{MicMode, Settings};
        struct NoStages;
        impl TextStages for NoStages {}
        if std::env::var_os("TFL_ENGINE_DIR").is_some() || std::env::var_os("TFL_MODEL").is_some() {
            return;
        }
        let gone = std::env::temp_dir().join(format!("tfl-noengine-{}", std::process::id()));
        let settings = Arc::new(SettingsStore::in_memory(Settings {
            engine_dir: Some(gone.display().to_string()),
            model_path: Some(gone.join("m.bin").display().to_string()),
            ..Settings::default()
        }));
        let config = AudioConfig {
            mode: MicMode::PushToTalk,
            device: None,
            preroll_ms: 0,
        };
        let (capture, _fed) = Capture::spawn_fed(config, vec![0.5; 16_000], 16_000);
        let bus = Arc::new(EventBus::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        bus.subscribe(move |e| log.locked().push(e.clone()));
        let pipeline = Pipeline::spawn(Deps {
            capture: capture.clone(),
            engine: Engine::new(bus.clone(), gone.clone()),
            settings,
            bus,
            stages: Arc::new(NoStages),
            paste: Arc::new(|_| Ok(Delivery::Pasted(None))),
        });
        pipeline.start_take();
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until
            && !seen
                .locked()
                .iter()
                .any(|e| matches!(e, Event::DictationDone(_)))
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(100));
        let seen = seen.locked().clone();
        assert!(seen.contains(&Event::Error {
            stage: "engine".into(),
            message: ENGINE_MISSING.into()
        }));
        assert!(
            !seen.iter().any(|e| matches!(e, Event::Level { .. })),
            "no level meter ran"
        );
        assert_eq!(pipeline.state(), PipelineState::Idle);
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
        m.on(Input::PttDown(0), false);
        m.on(Input::PttUp(600), false);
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
        m.on(Input::PttDown(0), false);
        m.on(Input::PttUp(3000), false);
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
        m.on(Input::PttDown(0), false);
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
        m.on(Input::Toggle(0), false);
        let a = m.on(Input::TimeLimit(300_000), false);
        assert!(a.contains(&Action::FinishCapture));
        assert!(a.contains(&Action::LimitCue));
        assert_eq!(m.state, S::Transcribing);
        m.on(Input::Captured(loud(16)), false);
        m.on(Input::Transcribed(Ok(tr(JFK))), false);
        let a = m.on(Input::Pasted(Ok(Delivery::Pasted(None))), false);
        let note = Action::Publish(Event::Error {
            stage: "recording".into(),
            message: LIMIT_NOTE.into(),
        });
        assert!(a.contains(&note));
        // The note comes after `pasted` (which clears the header's error) and before idle.
        let at = |x: &Action| a.iter().position(|y| y == x).unwrap();
        assert!(at(&Action::Publish(Event::Pasted { target: None })) < at(&note));
        assert_eq!(states(&a), [S::Idle]);
        assert_eq!(
            a.last(),
            Some(&Action::Publish(Event::StateChanged { state: S::Idle }))
        );
        // The next take starts clean: a normal end has no cue and no note.
        let a = ptt_run(&mut m, false, JFK);
        let a2 = m.on(Input::Pasted(Ok(Delivery::Pasted(None))), false);
        let all: Vec<_> = a.iter().chain(&a2).collect();
        assert!(!all.contains(&&Action::LimitCue));
        assert!(!all.contains(&&note));
    }

    const SENTENCE: &str = "We ship it on Friday.";

    fn looping(times: usize, tail: &str) -> Transcript {
        tr(&format!(
            " First part. {}{tail}",
            [SENTENCE; 40][..times].join(" ")
        ))
    }

    #[test]
    fn the_guard_leaves_a_clean_text_alone_and_never_asks_again() {
        let (t, g) = guard_loops(tr(JFK), || panic!("no loop, no second try"));
        assert_eq!((t.text.as_str(), g), (JFK, None));
    }

    #[test]
    fn the_guard_takes_a_clean_second_try() {
        let first = Transcript {
            ms: 100,
            ..looping(30, "")
        };
        let clean = Transcript {
            ms: 150,
            ..tr("First part. We ship it on Friday. Then more.")
        };
        let (t, g) = guard_loops(first, || Ok(clean));
        assert_eq!(g, Some(Repeats::Retried));
        assert_eq!(t.text, "First part. We ship it on Friday. Then more.");
        assert_eq!(t.ms, 250, "both requests count");
    }

    #[test]
    fn the_guard_cuts_a_loop_that_stays() {
        let (t, g) = guard_loops(looping(30, ""), || Ok(looping(35, "")));
        assert_eq!(g, Some(Repeats::Cut));
        assert_eq!(t.text, format!(" First part. {SENTENCE}"));
        // The longer cut text wins: the second try got further before it looped.
        let second = tr(&format!(
            "First part. {SENTENCE} Then it goes on. {}",
            [SENTENCE; 9].join(" ")
        ));
        let (t, _) = guard_loops(looping(30, ""), || Ok(second));
        assert!(t.text.contains("Then it goes on."), "{}", t.text);
        assert!(!cleanup::has_loop(&t.text));
    }

    #[test]
    fn a_failed_second_try_still_gives_the_cut_text() {
        let (t, g) = guard_loops(looping(30, ""), || Err("engine stopped".into()));
        assert_eq!(g, Some(Repeats::Cut));
        assert_eq!(t.text, format!(" First part. {SENTENCE}"));
    }

    #[test]
    fn a_cut_leaves_a_note_after_the_paste_and_a_trace() {
        let mut m = Machine::default();
        m.on(Input::PttDown(0), true);
        m.on(Input::PttUp(2000), true);
        m.on(Input::Captured(loud(16)), true);
        m.on(Input::Repeats(Repeats::Cut), true);
        m.on(Input::Transcribed(Ok(tr(JFK))), true);
        let a = m.on(Input::Refined("Refined.".into(), vec![]), true);
        let note = Action::Publish(Event::Error {
            stage: "transcription".into(),
            message: REPEAT_NOTE.into(),
        });
        assert!(!a.contains(&note), "nothing before the paste");
        let a = m.on(Input::Pasted(Ok(Delivery::Pasted(None))), true);
        let at = |x: &Action| a.iter().position(|y| y == x).unwrap();
        assert!(at(&Action::Publish(Event::Pasted { target: None })) < at(&note));
        let Some(Action::Publish(Event::DictationDone(d))) = a
            .iter()
            .find(|x| matches!(x, Action::Publish(Event::DictationDone(_))))
        else {
            panic!("no protocol");
        };
        assert_eq!(
            (d.stages[0].module, d.stages[0].outcome),
            ("repeats", "changed")
        );
        assert!(d.stages[0].reason.as_deref().unwrap().contains("cut"));
        assert_eq!(d.outcome, "pasted");
        // The next take starts clean; a retry that worked leaves a trace but no note.
        let mut all = ptt_run(&mut m, false, JFK);
        all.extend(m.on(Input::Pasted(Ok(Delivery::Pasted(None))), false));
        assert!(!all.contains(&note));
        m.on(Input::PttDown(0), false);
        m.on(Input::PttUp(2000), false);
        m.on(Input::Captured(loud(16)), false);
        m.on(Input::Repeats(Repeats::Retried), false);
        m.on(Input::Transcribed(Ok(tr(JFK))), false);
        let a = m.on(Input::Pasted(Ok(Delivery::Pasted(None))), false);
        assert!(!a.contains(&note));
    }

    #[test]
    fn external_take_for_modules() {
        let mut m = Machine::default();
        m.on(Input::ExternalStart(0), false);
        assert_eq!(m.state, S::Recording);
        // The PTT key does not end it, the module or the toggle does.
        assert!(m.on(Input::PttUp(900), false).is_empty());
        m.on(Input::ExternalStop(1000), false);
        assert_eq!(m.state, S::Transcribing);
        // A module cannot end a push-to-talk take.
        let mut m = Machine::default();
        m.on(Input::PttDown(0), false);
        assert!(m.on(Input::ExternalStop(1000), false).is_empty());
        assert!(m.on(Input::ExternalStart(1000), false).is_empty());
    }

    #[test]
    fn ids_count_up() {
        let mut m = Machine::default();
        for want in 1..=3 {
            let mut a = ptt_run(&mut m, false, JFK);
            a.extend(m.on(Input::Pasted(Ok(Delivery::Pasted(None))), false));
            assert_eq!(done(&a).id, Some(want));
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
        let mut a = m.on(Input::PttDown(0), StageKind::Silent);
        a.extend(m.on(Input::PttUp(2000), StageKind::None));
        a.extend(m.on(Input::Captured(loud(16)), StageKind::None));
        a.extend(m.on(Input::Transcribed(Ok(tr(JFK))), StageKind::None));
        assert!(a.contains(&Action::Refine(JFK.trim().into())));
        assert_eq!(m.state, S::Transcribing);
        a.extend(m.on(Input::Refined("Fixed.".into(), vec![]), StageKind::None));
        assert!(a.contains(&Action::Paste("Fixed.".into())));
        a.extend(m.on(
            Input::Pasted(Ok(Delivery::Pasted(Some(42)))),
            StageKind::None,
        ));
        assert_eq!(
            states(&a),
            vec![S::Recording, S::Transcribing, S::Pasting, S::Idle],
            "no Refining for a silent stage"
        );
        assert!(a.contains(&Action::Publish(Event::Pasted { target: Some(42) })));
    }

    #[test]
    fn refined_without_stage_is_ignored() {
        let mut m = Machine::default();
        m.on(Input::PttDown(0), false);
        m.on(Input::PttUp(2000), false);
        assert!(m.on(Input::Refined("x".into(), vec![]), false).is_empty());
        assert_eq!(m.state, S::Transcribing);
    }

    #[test]
    fn toggle_key_ends_a_module_take() {
        let mut m = Machine::default();
        m.on(Input::ExternalStart(0), false);
        let a = m.on(Input::Toggle(1500), false);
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
        let ext = || (Input::ExternalStart(0), Input::ExternalStop(3400));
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
            Input::PttDown(0),
            Input::PttUp(3400),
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
        a.extend(m.on(Input::Pasted(Ok(Delivery::Pasted(None))), true));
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
        assert_eq!(d.stats.dictations, 1);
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

    /// No text field had the focus (stage 1): the take ends `held`, nothing is announced as pasted, the
    /// text is in the protocol and the next take starts normally.
    #[test]
    fn a_held_paste_ends_the_take_as_held() {
        let mut m = Machine::default();
        let mut a = ptt_run(&mut m, false, JFK);
        a.extend(m.on(Input::Pasted(Ok(Delivery::Held)), false));
        assert!(a.contains(&Action::Publish(Event::PasteHeld {
            hotkey: String::new()
        })));
        assert!(!a
            .iter()
            .any(|x| matches!(x, Action::Publish(Event::Pasted { .. }))));
        let d = done(&a);
        assert_eq!((d.outcome, d.reason), ("held", None));
        assert_eq!(d.text.as_deref(), Some(JFK.trim()));
        assert_eq!(m.state, S::Idle);
        assert!(ptt_run(&mut m, false, JFK).contains(&Action::StartCapture));
    }

    #[test]
    fn protocol_cancel_by_esc() {
        let mut m = Machine::default();
        let mut a = m.on(Input::PttDown(0), true);
        a.extend(m.on(Input::Cancel, true));
        let d = done(&a);
        assert_eq!((d.outcome, d.reason.as_deref()), ("cancelled", None));
        assert_eq!(
            (d.id, d.raw.as_deref(), d.transcribe_ms),
            (None, None, None)
        );
    }

    #[test]
    fn protocol_dropped_as_silence_keeps_what_whisper_said() {
        let mut m = Machine::default();
        let mut a = m.on(Input::PttDown(0), false);
        a.extend(m.on(Input::PttUp(3000), false));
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
        let mut a = m.on(Input::PttDown(0), false);
        a.extend(m.on(Input::PttUp(100), false));
        let d = done(&a);
        assert_eq!(
            (d.outcome, d.reason.as_deref()),
            ("dropped", Some("too_short"))
        );
    }

    #[test]
    fn protocol_counts_engine_restarts() {
        let mut m = Machine::default();
        m.on(Input::PttDown(0), false);
        m.on(Input::PttUp(2000), false);
        m.on(Input::Captured(loud(16)), false);
        m.on(Input::EngineRestarted, false);
        let mut a = m.on(Input::Transcribed(Ok(tr(JFK))), false);
        a.extend(m.on(Input::Pasted(Ok(Delivery::Pasted(None))), false));
        let d = done(&a);
        assert_eq!((d.outcome, d.engine_restarts), ("pasted", 1));
        // A restart that did not help: failed, still counted.
        m.on(Input::PttDown(3000), false);
        m.on(Input::PttUp(5000), false);
        m.on(Input::Captured(loud(16)), false);
        m.on(Input::EngineRestarted, false);
        let d = done(&m.on(Input::Transcribed(Err("engine gone".into())), false));
        assert_eq!((d.outcome, d.engine_restarts), ("failed", 1));
        // Outside a transcription it means nothing.
        assert!(m.on(Input::EngineRestarted, false).is_empty());
    }

    #[test]
    fn protocol_failure_names_the_stage_and_counts() {
        let mut m = Machine::default();
        m.on(Input::PttDown(0), false);
        m.on(Input::PttUp(1000), false);
        m.on(Input::Captured(loud(1)), false);
        let d = done(&m.on(Input::Transcribed(Err("no engine".into())), false));
        assert_eq!(d.outcome, "failed");
        assert_eq!(d.reason.as_deref(), Some("transcription: no engine"));
        // Next take: counters go on, the take fields start empty.
        let mut a = ptt_run(&mut m, false, JFK);
        a.extend(m.on(Input::Pasted(Ok(Delivery::Pasted(None))), false));
        let d = done(&a);
        assert_eq!(d.stats.dictations, 2);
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
            m.on(Input::Pasted(Ok(Delivery::Pasted(None))), false);
            assert_eq!(m.state, S::Idle, "round {i}");
        }
    }
}
