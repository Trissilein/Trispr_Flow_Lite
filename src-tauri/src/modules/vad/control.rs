//! Decides when to start and end a take. Pure: samples and the pipeline state
//! go in, actions come out. The module's worker (`mod.rs`) executes them.
//!
//! Rules:
//! - Start only when the pipeline is idle and no paste happened a moment ago
//!   (our own paste must not start the next take).
//! - Speech that begins while the pipeline is busy (the user keeps talking
//!   during transcription) is remembered and starts a take as soon as the
//!   pipeline is idle; the pre-roll holds what was said meanwhile.
//! - End only a take that this module started. A push-to-talk or toggle take
//!   is never touched: the detector only watches while it runs.
//! - A take that turns out to be noise (`Edge::Stuck`) is cancelled.

use super::detect::{Detector, Edge, Tuning, FRAME};
use crate::core::pipeline::PipelineState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Start,
    Stop,
    Cancel,
}

#[derive(Clone, Copy, Debug)]
pub struct Env {
    pub state: PipelineState,
    /// A paste happened a moment ago.
    pub lockout: bool,
}

/// Frames the pipeline may take to report `Recording` after `start_take`.
const REQUEST_FRAMES: u32 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Own {
    No,
    /// `start_take` sent, `Recording` not seen yet (frames waited).
    Requested(u32),
    Running,
}

pub struct Controller {
    det: Detector,
    buf: Vec<f32>,
    own: Own,
    /// Speech is going on, but starting was not possible.
    pending: bool,
}

impl Controller {
    pub fn new(tuning: Tuning) -> Self {
        Self {
            det: Detector::new(tuning),
            buf: Vec::with_capacity(2 * FRAME),
            own: Own::No,
            pending: false,
        }
    }

    pub fn detector(&self) -> &Detector {
        &self.det
    }

    pub fn set_tuning(&mut self, tuning: Tuning) {
        self.det.set_tuning(tuning);
    }

    /// True while this module's own take runs.
    pub fn owns_take(&self) -> bool {
        self.own != Own::No
    }

    /// Forget everything (module paused or mic mode changed). Returns `Stop`
    /// when a take of this module is still running.
    pub fn reset(&mut self, tuning: Tuning) -> Option<Act> {
        let stop = self.owns_take().then_some(Act::Stop);
        *self = Self::new(tuning);
        stop
    }

    /// Feed any number of samples; each completed 10 ms frame may give an action.
    pub fn feed(&mut self, samples: &[f32], env: Env) -> Vec<Act> {
        let mut out = Vec::new();
        self.buf.extend_from_slice(samples);
        let mut used = 0;
        while self.buf.len() - used >= FRAME {
            let frame = &self.buf[used..used + FRAME];
            let edge = self.det.frame(frame);
            used += FRAME;
            if let Some(act) = self.step(edge, env) {
                out.push(act);
            }
        }
        self.buf.drain(..used);
        out
    }

    fn step(&mut self, edge: Option<Edge>, env: Env) -> Option<Act> {
        self.own = match self.own {
            Own::Requested(_) if env.state == PipelineState::Recording => Own::Running,
            Own::Requested(n) if n >= REQUEST_FRAMES => Own::No,
            Own::Requested(n) => Own::Requested(n + 1),
            // Esc, time limit or the toggle key ended it: nothing left to stop.
            Own::Running if env.state != PipelineState::Recording => Own::No,
            other => other,
        };
        let can_start = env.state == PipelineState::Idle && !env.lockout && self.own == Own::No;
        match edge {
            Some(Edge::Onset) => {
                if can_start {
                    return Some(self.start());
                }
                self.pending = self.own == Own::No;
            }
            Some(Edge::Offset) => {
                self.pending = false;
                if self.own != Own::No {
                    self.own = Own::No;
                    return Some(Act::Stop);
                }
            }
            Some(Edge::Stuck) => {
                self.pending = false;
                if self.own != Own::No {
                    self.own = Own::No;
                    return Some(Act::Cancel);
                }
            }
            None => {
                if self.pending && can_start && self.det.speech() {
                    return Some(self.start());
                }
            }
        }
        None
    }

    fn start(&mut self) -> Act {
        self.pending = false;
        self.own = Own::Requested(0);
        Act::Start
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PipelineState as S;

    fn tone(frames: usize) -> Vec<f32> {
        (0..frames * FRAME)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                0.2 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin()
                    * (1.0 + 0.5 * (2.0 * std::f32::consts::PI * 4.0 * t).sin())
            })
            .collect()
    }

    fn env(state: S) -> Env {
        Env {
            state,
            lockout: false,
        }
    }

    fn acts(c: &mut Controller, samples: &[f32], e: Env) -> Vec<Act> {
        c.feed(samples, e)
    }

    fn ctl() -> Controller {
        let mut c = Controller::new(Tuning::new(3, 300));
        acts(&mut c, &vec![0.0; 50 * FRAME], env(S::Idle));
        c
    }

    #[test]
    fn leaves_a_hotkey_take_alone() {
        let mut c = ctl();
        // Push-to-talk take in progress: speech and its end change nothing.
        assert!(acts(&mut c, &tone(100), env(S::Recording)).is_empty());
        assert!(acts(&mut c, &vec![0.0; 100 * FRAME], env(S::Recording)).is_empty());
        assert!(!c.owns_take());
    }

    #[test]
    fn starts_once_stops_once() {
        let mut c = ctl();
        assert_eq!(acts(&mut c, &tone(60), env(S::Idle)), [Act::Start]);
        assert!(c.owns_take());
        assert!(acts(&mut c, &tone(60), env(S::Recording)).is_empty());
        assert_eq!(
            acts(&mut c, &vec![0.0; 100 * FRAME], env(S::Recording)),
            [Act::Stop]
        );
        assert!(!c.owns_take());
    }

    #[test]
    fn a_take_ended_by_someone_else_is_not_stopped_again() {
        let mut c = ctl();
        assert_eq!(acts(&mut c, &tone(30), env(S::Idle)), [Act::Start]);
        acts(&mut c, &tone(5), env(S::Recording));
        // Esc: the pipeline is idle again while the speech goes on.
        acts(&mut c, &tone(5), env(S::Idle));
        assert!(!c.owns_take());
        // The user now takes a toggle take; the end of the speech must not end it.
        acts(&mut c, &tone(10), env(S::Recording));
        assert!(acts(&mut c, &vec![0.0; 100 * FRAME], env(S::Recording)).is_empty());
    }

    #[test]
    fn after_the_time_limit_the_next_onset_starts_a_take() {
        let mut c = ctl();
        assert_eq!(acts(&mut c, &tone(30), env(S::Idle)), [Act::Start]);
        acts(&mut c, &tone(30), env(S::Recording));
        // The limit ended the take; the speaker does not pause: no new take
        // (same as after Esc), the old onset is spent.
        assert!(acts(&mut c, &tone(30), env(S::Transcribing)).is_empty());
        assert!(acts(&mut c, &tone(60), env(S::Idle)).is_empty());
        assert!(!c.owns_take());
        // A pause and the next onset start one as usual.
        assert!(acts(&mut c, &vec![0.0; 100 * FRAME], env(S::Idle)).is_empty());
        assert_eq!(acts(&mut c, &tone(60), env(S::Idle)), [Act::Start]);
    }

    #[test]
    fn speech_during_busy_time_starts_when_idle() {
        let mut c = ctl();
        assert!(acts(&mut c, &tone(40), env(S::Transcribing)).is_empty());
        // Idle but a paste just happened: still held back.
        let locked = Env {
            state: S::Idle,
            lockout: true,
        };
        assert!(acts(&mut c, &tone(10), locked).is_empty());
        assert_eq!(acts(&mut c, &tone(10), env(S::Idle)), [Act::Start]);
    }

    #[test]
    fn noise_that_never_varies_is_cancelled() {
        let mut c = ctl();
        let mut r = 1u32;
        let noise: Vec<f32> = (0..500 * FRAME)
            .map(|_| {
                r ^= r << 13;
                r ^= r >> 17;
                r ^= r << 5;
                (r as f32 / u32::MAX as f32 - 0.5) * 0.3
            })
            .collect();
        let got = acts(&mut c, &noise[..20 * FRAME], env(S::Idle));
        assert_eq!(
            got,
            [Act::Start],
            "a step to loud noise looks like speech first"
        );
        let more = acts(&mut c, &noise[20 * FRAME..], env(S::Recording));
        assert_eq!(more, [Act::Cancel]);
        assert!(!c.owns_take());
    }

    #[test]
    fn reset_stops_an_own_take() {
        let mut c = ctl();
        acts(&mut c, &tone(30), env(S::Idle));
        assert_eq!(c.reset(Tuning::new(3, 300)), Some(Act::Stop));
        assert_eq!(c.reset(Tuning::new(3, 300)), None);
    }
}
