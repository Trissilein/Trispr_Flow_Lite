//! Is the audio collected from the tap the audio of this take? The tap is a second path (its own
//! resampler, bounded queues): a dropped frame shifts all that follows, another take differs
//! altogether. Only a yes lets the chunk transcripts stand in for the audio.

use crate::core::detect::RATE;

/// Compared stretch: 100 ms.
const BLOCK: usize = RATE / 10;
/// Tap and take may disagree by a few samples at the seam of backlog and live frames; a dropped
/// frame is 160 or more.
const SEAM: isize = 32;
/// The collected audio may begin this much before the take (a pre-roll ring that moved on).
const MAX_LAG: isize = RATE as isize;
/// Difference allowed, as a share of the block's energy (the resamplers can differ by a
/// fraction of a sample).
// ponytail: a device whose buffers are no multiple of the resampling ratio may miss this on
// hissy speech and get the single pass; a tap aligned to the take would end that.
const TOLERANCE: f32 = 0.4;
/// A difference this small ends the search for the lag.
const SAME: f32 = 1e-4;

/// The position in `take` where `got` ends; `None` unless every block of `got` is found there.
/// `seam` is where the backlog in `got` ends and the live frames begin: the tap's resampler may
/// repeat a few samples there, so no block reaches across it.
pub fn follows(got: &[f32], seam: usize, take: &[f32]) -> Option<usize> {
    let energy = |s: &[f32]| s.iter().map(|v| v * v).sum::<f32>();
    // The loudest block past any lag tells the lag best.
    let (blocks, _) = got.get(MAX_LAG as usize..)?.as_chunks::<BLOCK>();
    let loudest = blocks
        .iter()
        .map(|b| energy(b))
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let (anchor, peak) = (MAX_LAG as usize + loudest.0 * BLOCK, loudest.1);
    // Silence differs by its noise: allow what is 26 dB under the loudest block, at most -54 dBFS.
    let quiet = (peak / 400.0).clamp(1e-9, BLOCK as f32 * 4e-6) / TOLERANCE;
    // How much `got[at..to]` differs from `take`, `lag` samples earlier.
    let miss = |at: usize, to: usize, lag: isize| {
        let end = got.len().min(to);
        // What was recorded before the take began has nothing to match.
        let from = at.max(lag.max(0) as usize).min(end);
        let shifted = |i: usize| i.wrapping_add_signed(-lag);
        let Some(same) = take.get(shifted(from)..shifted(end)) else {
            return f32::INFINITY;
        };
        let (mut diff, mut own) = (0.0, quiet);
        for (g, t) in got[from..end].iter().zip(same) {
            diff += (g - t) * (g - t);
            own += t * t;
        }
        diff / own
    };
    let best = |at: usize, to: usize, from: isize, until: isize| {
        let mut best = (f32::INFINITY, from);
        for lag in from..=until {
            let difference = miss(at, to, lag);
            if difference < best.0 {
                best = (difference, lag);
            }
            if best.0 < SAME {
                break;
            }
        }
        best
    };
    let (_, mut lag) = best(anchor, anchor + BLOCK, -SEAM, MAX_LAG);
    let (first, seam) = (lag.max(0) as usize, seam.min(got.len()));
    // Backwards from the seam, then onwards from it.
    let backlog = (first..seam).rev().step_by(BLOCK);
    let backlog = backlog.map(|last| ((last + 1).saturating_sub(BLOCK), last + 1));
    let live = (seam..got.len()).step_by(BLOCK).map(|at| (at, at + BLOCK));
    for (at, to) in backlog.chain(live) {
        if miss(at, to, lag) > TOLERANCE {
            let (difference, near) = best(at, to, lag - SEAM, lag + SEAM);
            if difference > TOLERANCE {
                return None;
            }
            lag = near;
        }
    }
    let end = got.len().checked_add_signed(-lag)?;
    (end <= take.len()).then_some(end)
}
