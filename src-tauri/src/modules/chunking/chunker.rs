//! Where a running take is cut: pure, samples in, cut positions out. Time is counted in samples.

use crate::core::detect::{Detector, Edge, Tuning, FRAME, RATE};

/// Nothing is sent before the take holds this much.
pub const THRESHOLD: usize = 20 * RATE;
/// No chunk shorter than this: Whisper pays for 30 s of audio however little it gets.
pub const MIN_CHUNK: usize = 10 * RATE;
/// Silence that counts as a pause; the cut lies in the middle of these 500 ms.
const PAUSE: usize = RATE / 2;
/// Speech is 9 dB over the noise floor, down to -65 dBFS (a quiet microphone); 30 dB under its own
/// recent peak counts as silence, so room noise after a digitally silent start does not hide pauses.
const TUNING: Tuning = Tuning {
    on_db: 9.0,
    off_db: 5.4,
    abs_db: -65.0,
    below_peak_db: 30.0,
    hang_frames: (PAUSE / FRAME) as u32,
};

pub struct Chunker {
    detector: Detector,
    /// Samples short of a frame.
    partial: Vec<f32>,
    at: usize,
    last_cut: usize,
    /// The latest pause not cut at yet. Before the threshold it lies under 20 s, so the first chunk
    /// stays under 28 s; later pauses are cut at once.
    pause: Option<usize>,
}

impl Default for Chunker {
    fn default() -> Self {
        Self {
            detector: Detector::new(TUNING),
            partial: Vec::new(),
            at: 0,
            last_cut: 0,
            pause: None,
        }
    }
}

impl Chunker {
    /// Feed any number of samples; returns the cuts they bring, as positions from the first sample.
    pub fn push(&mut self, samples: &[f32]) -> Vec<usize> {
        let mut cuts = Vec::new();
        self.partial.extend_from_slice(samples);
        let (frames, _) = self.partial.as_chunks::<FRAME>();
        let used = frames.len() * FRAME;
        for frame in frames {
            let edge = self.detector.frame(frame);
            self.at += FRAME;
            if edge == Some(Edge::Offset) {
                let middle = self.at - PAUSE / 2;
                if middle - self.last_cut >= MIN_CHUNK {
                    self.pause = Some(middle);
                }
            }
            if self.at >= THRESHOLD {
                if let Some(cut) = self.pause.take() {
                    self.last_cut = cut;
                    cuts.push(cut);
                }
            }
        }
        self.partial.drain(..used);
        cuts
    }
}
