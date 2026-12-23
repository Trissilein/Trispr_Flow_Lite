//! Speech detector: band-limited energy against an adaptive noise floor,
//! with hysteresis and a minimum speech duration. Pure, no allocation per
//! frame, tested on synthetic and recorded signals (`modules/vad/scenarios`).
//! For optional modules (hands-free, pause cuts); dictation itself needs none.
//!
//! Why energy and not a model: no dependency, about 100 lines, and it only has
//! to answer "is someone talking to me" for a hands-free dictation, not to cut
//! words precisely (the pre-roll and the grace time cover the edges).
//!
//! Per 10 ms frame:
//! 1. Level: mean square after a 250 to 3500 Hz band-pass. Rumble, hum and
//!    hiss are mostly outside that band, and the high-pass removes DC.
//! 2. Noise floor: follows quiet frames down fast (100 ms) and up slowly
//!    (2.5 s), and stands still while speech is detected.
//! 3. Onset: a leaky score (+1 for a frame above the on-threshold, -2 for one
//!    below). 12 points = 120 ms of mostly loud frames. A key click is 5 to
//!    40 ms and never gets there; the first syllable of a word does.
//! 4. Offset: `hang_frames` frames in a row below the off-threshold (lower
//!    than the on-threshold: hysteresis, so a soft word end does not cut).
//! 5. Stuck guard: speech whose level moves less than 6 dB in 3 s is a
//!    machine (fan, vacuum cleaner starting), not a person. It ends as
//!    `Edge::Stuck` and the floor jumps to that level.

use std::collections::VecDeque;

pub const RATE: usize = 16_000;
/// Analysis frame: 10 ms.
pub const FRAME: usize = 160;

/// On-threshold above the noise floor in dB, sensitivity 1 (hard to trigger)
/// to 5 (easy). 12 dB is typical speech against a quiet room with margin;
/// 6 dB still ignores steady noise but reacts to soft speech.
const ON_DB: [f32; 5] = [18.0, 15.0, 12.0, 9.0, 6.0];
/// The off-threshold is this share of the on-threshold (hysteresis).
const OFF_SHARE: f32 = 0.6;
/// Never trigger below this band level, whatever the floor says (about -52 dBFS):
/// a dead-quiet room must not turn the mic's own hiss into "speech".
const ABS_ON_DB: f32 = -52.0;
const FLOOR_MIN_DB: f32 = -75.0;
const FLOOR_DOWN: f32 = 0.10;
const FLOOR_UP: f32 = 0.004;
/// Frames of leaky score that make an onset (120 ms).
pub const MIN_SPEECH_FRAMES: u32 = 12;
/// Silence after the last word before a take ends, counting the core's grace
/// time: the take keeps recording for `grace_ms` after `stop_take`, so the
/// detector waits this much less.
pub const HANGOVER_MS: u32 = 1500;
/// Shortest wait for the end, whatever the grace time (a breath inside a sentence is up to 250 ms).
pub const MIN_HANG_MS: u32 = 300;
/// How fast the recent speech peak falls, per frame.
const PEAK_DECAY_DB: f32 = 0.02;
const STUCK_FRAMES: usize = 300;
const STUCK_RANGE_DB: f32 = 6.0;

/// Sensitivity is the only user setting; everything else follows from it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    pub on_db: f32,
    pub off_db: f32,
    /// Never trigger below this band level (dBFS), whatever the floor says; off 3 dB lower.
    pub abs_db: f32,
    /// Also quiet: this far under the recent speech peak, whatever the floor says (a floor learned
    /// from digital silence sits under the room noise). Infinite: only the floor counts.
    pub below_peak_db: f32,
    pub hang_frames: u32,
}

impl Tuning {
    /// `sensitivity` 1 to 5 (clamped), `grace_ms` from the core settings.
    pub fn new(sensitivity: u8, grace_ms: u32) -> Self {
        let on_db = ON_DB[sensitivity.clamp(1, 5) as usize - 1];
        let hang_ms = HANGOVER_MS.saturating_sub(grace_ms).max(MIN_HANG_MS);
        Self {
            on_db,
            off_db: on_db * OFF_SHARE,
            abs_db: ABS_ON_DB,
            below_peak_db: f32::INFINITY,
            hang_frames: hang_ms / 10,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Onset,
    Offset,
    /// Speech that never varies: noise. Treated like an offset plus a discard.
    Stuck,
}

/// Second-order section (RBJ cookbook, Q = 1/sqrt 2), transposed direct form II.
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn new(high_pass: bool, fc: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * fc / RATE as f64;
        let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let c = w.cos();
        let a0 = 1.0 + alpha;
        let b = if high_pass {
            [(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0]
        } else {
            [(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0]
        };
        Self {
            b: b.map(|v| v / a0),
            a: [-2.0 * c / a0, (1.0 - alpha) / a0],
            z: [0.0; 2],
        }
    }

    fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

pub struct Detector {
    tuning: Tuning,
    band: [Biquad; 2],
    floor_db: f32,
    have_floor: bool,
    peak_db: f32,
    speech: bool,
    score: u32,
    quiet: u32,
    /// Levels since the onset, for the stuck guard.
    hist: VecDeque<f32>,
}

impl Detector {
    pub fn new(tuning: Tuning) -> Self {
        Self {
            tuning,
            band: [Biquad::new(true, 250.0), Biquad::new(false, 3500.0)],
            floor_db: FLOOR_MIN_DB,
            have_floor: false,
            peak_db: f32::NEG_INFINITY,
            speech: false,
            score: 0,
            quiet: 0,
            hist: VecDeque::with_capacity(STUCK_FRAMES),
        }
    }

    pub fn set_tuning(&mut self, tuning: Tuning) {
        self.tuning = tuning;
    }

    pub fn speech(&self) -> bool {
        self.speech
    }

    pub fn on_threshold_db(&self) -> f32 {
        (self.floor_db + self.tuning.on_db).max(self.tuning.abs_db)
    }

    fn off_threshold_db(&self) -> f32 {
        (self.floor_db + self.tuning.off_db)
            .max(self.tuning.abs_db - 3.0)
            .max(self.peak_db - self.tuning.below_peak_db)
    }

    /// One 10 ms frame (`FRAME` samples, 16 kHz mono).
    pub fn frame(&mut self, x: &[f32]) -> Option<Edge> {
        let mut sum = 0.0f64;
        for &s in x {
            let hp = self.band[0].next(s as f64);
            let y = self.band[1].next(hp);
            sum += y * y;
        }
        let e = 10.0 * (sum / x.len().max(1) as f64 + 1e-12).log10() as f32;
        if !self.have_floor {
            // The first frame sets the floor, so steady noise from the start never triggers.
            self.have_floor = true;
            self.floor_db = e.max(FLOOR_MIN_DB);
        }
        self.peak_db = (self.peak_db - PEAK_DECAY_DB).max(e);
        let (on, off) = (self.on_threshold_db(), self.off_threshold_db());

        if !self.speech {
            if e > on {
                self.score += 1;
            } else {
                self.score = self.score.saturating_sub(2);
                self.follow_floor(e);
            }
            if self.score >= MIN_SPEECH_FRAMES {
                self.speech = true;
                self.quiet = 0;
                self.hist.clear();
                return Some(Edge::Onset);
            }
            return None;
        }

        if self.hist.len() == STUCK_FRAMES {
            self.hist.pop_front();
        }
        self.hist.push_back(e);
        if e < off {
            self.quiet += 1;
        } else {
            self.quiet = 0;
        }
        if self.quiet >= self.tuning.hang_frames {
            self.speech = false;
            self.score = 0;
            return Some(Edge::Offset);
        }
        if self.hist.len() == STUCK_FRAMES {
            let (lo, hi) = self
                .hist
                .iter()
                .fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
            if hi - lo < STUCK_RANGE_DB {
                self.floor_db = self.hist.iter().sum::<f32>() / STUCK_FRAMES as f32;
                self.speech = false;
                self.score = 0;
                return Some(Edge::Stuck);
            }
        }
        None
    }

    /// Quiet frames pull the floor down fast; frames only a little above it
    /// push it up slowly. Frames above the on-threshold never count (checked
    /// by the caller).
    fn follow_floor(&mut self, e: f32) {
        let rate = if e < self.floor_db {
            FLOOR_DOWN
        } else {
            FLOOR_UP
        };
        self.floor_db = (self.floor_db + rate * (e - self.floor_db)).max(FLOOR_MIN_DB);
    }
}
