//! The dictation state machine, in one place:
//! Idle -> Recording -> Transcribing -> [Refining] -> Pasting -> Idle.
//!
//! `Machine` is pure: inputs in, actions out, fully tested. `Pipeline` runs
//! it on one thread that blocks on a channel (no timer at idle) and executes
//! slow actions on short-lived worker threads that report back as inputs.

use crate::core::audio::{Capture, Captured};
use crate::core::cleanup::{self, AudioInfo};
use crate::core::engine::Engine;
use crate::core::events::{Event, EventBus};
use crate::core::paste;
use crate::core::settings::SettingsStore;
use serde::Serialize;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
}

#[derive(Debug)]
pub enum Input {
    PttDown { at_ms: u64 },
    PttUp { at_ms: u64 },
    Toggle { at_ms: u64 },
    CaptureFailed(String),
    Captured(Captured),
    Transcribed(Result<String, String>),
    Refined(String),
    Pasted(Result<(), String>),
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

/// Text stages offered by modules (refinement). Core does not know which.
pub trait TextStages: Send + Sync {
    /// True when an enabled module will transform the text.
    fn has_stage(&self) -> bool;
    /// Run all stages; returns the input text when a stage fails or misses its deadline.
    fn run(&self, text: &str) -> String;
}

#[derive(Debug)]
pub struct Machine {
    pub state: PipelineState,
    trigger: Trigger,
    pressed_at: u64,
    held_ms: u64,
    peak_rms: f32,
    raw: String,
    pasted_chars: usize,
    with_stage: bool,
}

impl Default for Machine {
    fn default() -> Self {
        Self {
            state: PipelineState::Idle,
            trigger: Trigger::Ptt,
            pressed_at: 0,
            held_ms: 0,
            peak_rms: 0.0,
            raw: String::new(),
            pasted_chars: 0,
            with_stage: false,
        }
    }
}

impl Machine {
    fn go(&mut self, state: PipelineState, out: &mut Vec<Action>) {
        self.state = state;
        out.push(Action::Publish(Event::StateChanged { state }));
    }

    fn fail(&mut self, stage: &str, message: String, out: &mut Vec<Action>) {
        out.push(Action::Publish(Event::Error {
            stage: stage.into(),
            message,
        }));
        self.go(PipelineState::Idle, out);
    }

    /// `with_stage` is read when a take starts and holds for that dictation.
    pub fn on(&mut self, input: Input, with_stage: bool) -> Vec<Action> {
        use PipelineState as S;
        let mut out = Vec::new();
        match (self.state, input) {
            (S::Idle, Input::PttDown { at_ms }) => {
                self.begin(Trigger::Ptt, at_ms, with_stage, &mut out)
            }
            (S::Idle, Input::Toggle { at_ms }) => {
                self.begin(Trigger::Toggle, at_ms, with_stage, &mut out)
            }
            (S::Recording, Input::PttUp { at_ms }) if self.trigger == Trigger::Ptt => {
                self.end(at_ms, &mut out)
            }
            (S::Recording, Input::Toggle { at_ms }) if self.trigger == Trigger::Toggle => {
                self.end(at_ms, &mut out)
            }
            (S::Recording | S::Transcribing, Input::CaptureFailed(msg)) => {
                self.fail("microphone", msg, &mut out)
            }
            (S::Transcribing, Input::Captured(c)) => {
                self.peak_rms = c.peak_rms;
                out.push(Action::Transcribe(c.samples));
            }
            (S::Transcribing, Input::Transcribed(Err(msg))) => {
                self.fail("transcription", msg, &mut out)
            }
            (S::Transcribing, Input::Transcribed(Ok(raw))) => {
                let text = cleanup::clean(&raw);
                let info = AudioInfo {
                    held_ms: self.held_ms,
                    peak_rms: self.peak_rms,
                };
                if let Some(reason) = cleanup::drop_reason(&text, info) {
                    out.push(Action::Publish(Event::Dropped {
                        reason: reason.into(),
                    }));
                    self.go(S::Idle, &mut out);
                } else if self.with_stage {
                    self.raw = raw;
                    self.go(S::Refining, &mut out);
                    out.push(Action::Refine(text));
                } else {
                    self.deliver(raw, text, &mut out);
                }
            }
            (S::Refining, Input::Refined(text)) => {
                let raw = std::mem::take(&mut self.raw);
                self.deliver(raw, text, &mut out);
            }
            (S::Pasting, Input::Pasted(Ok(()))) => {
                out.push(Action::Publish(Event::Pasted {
                    chars: self.pasted_chars,
                }));
                self.go(S::Idle, &mut out)
            }
            (S::Pasting, Input::Pasted(Err(msg))) => self.fail("paste", msg, &mut out),
            (_, other) => log::debug!("pipeline: ignored {other:?} in {:?}", self.state),
        }
        out
    }

    fn begin(&mut self, trigger: Trigger, at_ms: u64, with_stage: bool, out: &mut Vec<Action>) {
        self.trigger = trigger;
        self.pressed_at = at_ms;
        self.with_stage = with_stage;
        // State first: the level meter started by StartCapture runs while Recording.
        self.go(PipelineState::Recording, out);
        out.push(Action::StartCapture);
    }

    fn end(&mut self, at_ms: u64, out: &mut Vec<Action>) {
        self.held_ms = at_ms.saturating_sub(self.pressed_at);
        if self.held_ms < MIN_HOLD_MS {
            out.push(Action::CancelCapture);
            out.push(Action::Publish(Event::Dropped {
                reason: "too_short".into(),
            }));
            self.go(PipelineState::Idle, out);
        } else {
            out.push(Action::FinishCapture);
            self.go(PipelineState::Transcribing, out);
        }
    }

    fn deliver(&mut self, raw: String, text: String, out: &mut Vec<Action>) {
        self.pasted_chars = text.chars().count();
        out.push(Action::Publish(Event::TextReady {
            raw,
            text: text.clone(),
        }));
        self.go(PipelineState::Pasting, out);
        out.push(Action::Paste(text));
    }
}

/// Runs the machine. Cloneable handle; inputs go through `send`.
pub struct Pipeline {
    tx: Mutex<Sender<Input>>,
    state: Arc<Mutex<PipelineState>>,
    epoch: Instant,
}

pub struct Deps {
    pub capture: Arc<Capture>,
    pub engine: Arc<Engine>,
    pub settings: Arc<SettingsStore>,
    pub bus: Arc<EventBus>,
    pub stages: Arc<dyn TextStages>,
}

impl Pipeline {
    pub fn spawn(deps: Deps) -> Arc<Self> {
        let (tx, rx) = channel::<Input>();
        let state = Arc::new(Mutex::new(PipelineState::Idle));
        let pipeline = Arc::new(Self {
            tx: Mutex::new(tx.clone()),
            state: state.clone(),
            epoch: Instant::now(),
        });
        std::thread::Builder::new()
            .name("pipeline".into())
            .spawn(move || {
                let mut machine = Machine::default();
                while let Ok(input) = rx.recv() {
                    let with_stage =
                        matches!(machine.state, PipelineState::Idle) && deps.stages.has_stage();
                    for action in machine.on(input, with_stage) {
                        execute(action, &deps, &tx, &state);
                    }
                }
            })
            .expect("spawn pipeline thread");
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
}

fn worker(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        log::error!("pipeline: cannot spawn {name}: {e}");
    }
}

fn execute(action: Action, d: &Deps, tx: &Sender<Input>, state: &Arc<Mutex<PipelineState>>) {
    match action {
        Action::StartCapture => {
            if let Err(e) = d.capture.start() {
                let _ = tx.send(Input::CaptureFailed(e));
                return;
            }
            d.engine.warm_async(d.settings.get());
            // Level meter, only while recording.
            let (capture, bus, st) = (d.capture.clone(), d.bus.clone(), state.clone());
            worker("level", move || {
                while *st.lock().unwrap_or_else(|e| e.into_inner()) == PipelineState::Recording {
                    bus.publish(Event::Level {
                        rms: capture.level(),
                    });
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
        }
        Action::FinishCapture => {
            let (capture, tx, grace) = (d.capture.clone(), tx.clone(), d.settings.get().grace_ms);
            worker("finish", move || {
                let _ = tx.send(match capture.finish(grace) {
                    Ok(c) => Input::Captured(c),
                    Err(e) => Input::CaptureFailed(e),
                });
            });
        }
        Action::CancelCapture => d.capture.cancel(),
        Action::Transcribe(samples) => {
            let (engine, tx, settings) = (d.engine.clone(), tx.clone(), d.settings.get());
            worker("transcribe", move || {
                let _ = tx.send(Input::Transcribed(engine.transcribe(&settings, &samples)));
            });
        }
        Action::Refine(text) => {
            let (stages, tx) = (d.stages.clone(), tx.clone());
            worker("refine", move || {
                let _ = tx.send(Input::Refined(stages.run(&text)));
            });
        }
        Action::Paste(text) => {
            let tx = tx.clone();
            worker("paste", move || {
                let _ = tx.send(Input::Pasted(paste::paste(&text)));
            });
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

    fn loud(samples: usize) -> Captured {
        Captured {
            samples: vec![0.1; samples],
            peak_rms: 0.2,
        }
    }

    /// Drive a full push-to-talk dictation; returns all actions.
    fn ptt_run(m: &mut Machine, stage: bool, text: &str) -> Vec<Action> {
        let mut all = m.on(Input::PttDown { at_ms: 0 }, stage);
        all.extend(m.on(Input::PttUp { at_ms: 2000 }, stage));
        all.extend(m.on(Input::Captured(loud(16)), stage));
        all.extend(m.on(Input::Transcribed(Ok(text.into())), stage));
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
        a.extend(m.on(Input::Pasted(Ok(())), false));
        assert!(a.contains(&Action::Publish(Event::Pasted {
            chars: JFK.trim().chars().count()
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
        assert!(a.contains(&Action::Publish(Event::TextReady {
            raw: " hallo welt".into(),
            text: "Hallo welt".into()
        })));
    }

    #[test]
    fn stage_inserts_refining() {
        let mut m = Machine::default();
        let mut a = ptt_run(&mut m, true, JFK);
        assert_eq!(m.state, S::Refining);
        assert!(a.contains(&Action::Refine(JFK.trim().into())));
        a.extend(m.on(Input::Refined("Refined.".into()), true));
        assert!(a.contains(&Action::Paste("Refined.".into())));
        assert!(a.contains(&Action::Publish(Event::TextReady {
            raw: JFK.into(),
            text: "Refined.".into()
        })));
        a.extend(m.on(Input::Pasted(Ok(())), true));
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
        m.on(Input::Transcribed(Ok(JFK.into())), true);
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
        assert!(m.on(Input::Pasted(Ok(())), false).is_empty());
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
        let a = m.on(Input::Transcribed(Ok(" Thank you.".into())), false);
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
            }),
            false,
        );
        let a = m.on(Input::Transcribed(Ok(" Ja.".into())), false);
        assert!(a.contains(&Action::Publish(Event::Dropped {
            reason: "silence".into()
        })));
    }

    #[test]
    fn many_dictations_in_a_row() {
        let mut m = Machine::default();
        for i in 0..50 {
            ptt_run(&mut m, i % 2 == 0, JFK);
            if i % 2 == 0 {
                m.on(Input::Refined("x y z".into()), true);
            }
            m.on(Input::Pasted(Ok(())), false);
            assert_eq!(m.state, S::Idle, "round {i}");
        }
    }
}
