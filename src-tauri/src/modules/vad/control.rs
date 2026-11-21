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
    frames: u64,
}

impl Controller {
    pub fn new(tuning: Tuning) -> Self {
        Self {
            det: Detector::new(tuning),
            buf: Vec::with_capacity(2 * FRAME),
            own: Own::No,
            pending: false,
            frames: 0,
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
    /// The `u64` is the index of the frame that caused it.
    pub fn feed(&mut self, samples: &[f32], env: Env) -> Vec<(u64, Act)> {
        let mut out = Vec::new();
        self.buf.extend_from_slice(samples);
        let mut used = 0;
        while self.buf.len() - used >= FRAME {
            let frame = &self.buf[used..used + FRAME];
            let edge = self.det.frame(frame);
            used += FRAME;
            self.frames += 1;
            if let Some(act) = self.step(edge, env) {
                out.push((self.frames - 1, act));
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
