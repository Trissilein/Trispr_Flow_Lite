//! The protocol of one dictation (`dictation_done` event) and the running
//! figures over the last dictations. Pure data, built by `pipeline::Machine`;
//! no clock, no timer. Text fields never go into the log.

use serde::Serialize;
use std::collections::VecDeque;

/// Dictations the running averages cover.
pub const STATS_WINDOW: usize = 20;

/// What one text stage did in one dictation.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct StageTrace {
    pub module: &'static str,
    /// `changed`, `unchanged`, `rejected`, `failed`, `timeout`, `skipped`.
    pub outcome: &'static str,
    /// Why, for `rejected`, `failed` and `skipped`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub ms: f64,
    /// The module's model (its `info()` entry "Model"), when the stage ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// What the stage ran with, e.g. the refinement preset "Summary (rewrite)".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// For `rejected`: the text the stage proposed and discarded. Protocol
    /// only, never logged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// A quick stage (`Module::silent_stage`); its time is not refinement time.
    #[serde(skip)]
    pub silent: bool,
}

/// One take from key press to its end, whatever the end was.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Dictation {
    /// `id` of the `text_ready` (and `pasted`) of this take; `None` when the
    /// take ended before a text was ready.
    pub id: Option<u64>,
    /// Unix time in ms when the take started.
    pub at_ms: u64,
    /// Key held (or toggle on; voiced time is not used here), without pre-roll and grace.
    pub take_ms: u64,
    /// Language code from settings; `None` for auto.
    pub language: Option<String>,
    /// Whisper's text as it came back.
    pub raw: Option<String>,
    /// After the rule-based cleanup.
    pub cleaned: Option<String>,
    /// What was pasted (or would have been).
    pub text: Option<String>,
    pub stages: Vec<StageTrace>,
    /// The `/inference` request alone, without an engine start.
    pub transcribe_ms: Option<u64>,
    /// All text stages together, when one that is not silent ran.
    pub refine_ms: Option<u64>,
    /// Whisper model file name.
    pub whisper_model: Option<String>,
    /// Engine restarts this take needed (failed request, or the engine had ended).
    pub engine_restarts: u32,
    /// `pasted`, `cancelled`, `dropped` or `failed`.
    pub outcome: &'static str,
    /// For `dropped` (`too_short`, `silence`, ...) and `failed` (`<stage>: <message>`).
    pub reason: Option<String>,
    /// Running figures including this dictation.
    pub stats: Stats,
}

/// Counters and averages, as `get_status` and `dictation_done` report them.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Stats {
    pub dictations: u64,
    pub pasted: u64,
    pub dropped: u64,
    pub cancelled: u64,
    pub failed: u64,
    /// Engine restarts since app start (self-healing, see `engine.rs`).
    pub engine_restarts: u64,
    /// Mean over the last `window` transcriptions.
    pub avg_transcribe_ms: Option<u64>,
    /// Mean over the last `window` dictations with refinement.
    pub avg_refine_ms: Option<u64>,
    pub window: usize,
}

/// The rolling windows behind `Stats`.
#[derive(Debug, Default)]
pub struct RunningStats {
    stats: Stats,
    transcribe: VecDeque<u64>,
    refine: VecDeque<u64>,
}

fn push(q: &mut VecDeque<u64>, v: u64) -> Option<u64> {
    if q.len() == STATS_WINDOW {
        q.pop_front();
    }
    q.push_back(v);
    Some(q.iter().sum::<u64>() / q.len() as u64)
}

impl RunningStats {
    /// Count `d` and return the figures including it.
    pub fn add(&mut self, d: &Dictation) -> Stats {
        let s = &mut self.stats;
        s.window = STATS_WINDOW;
        s.dictations += 1;
        match d.outcome {
            "pasted" => s.pasted += 1,
            "cancelled" => s.cancelled += 1,
            "dropped" => s.dropped += 1,
            _ => s.failed += 1,
        }
        s.engine_restarts += u64::from(d.engine_restarts);
        if let Some(ms) = d.transcribe_ms {
            s.avg_transcribe_ms = push(&mut self.transcribe, ms);
        }
        if let Some(ms) = d.refine_ms {
            s.avg_refine_ms = push(&mut self.refine, ms);
        }
        s.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(outcome: &'static str, transcribe: Option<u64>, refine: Option<u64>) -> Dictation {
        Dictation {
            outcome,
            transcribe_ms: transcribe,
            refine_ms: refine,
            ..Dictation::default()
        }
    }

    #[test]
    fn counts_and_rolling_means() {
        let mut r = RunningStats::default();
        let s = r.add(&d("pasted", Some(100), None));
        assert_eq!((s.dictations, s.pasted), (1, 1));
        assert_eq!(s.avg_transcribe_ms, Some(100));
        assert_eq!(s.avg_refine_ms, None, "no refinement yet");
        r.add(&d("cancelled", None, None));
        r.add(&d("dropped", Some(300), None));
        let s = r.add(&d("failed", None, Some(500)));
        assert_eq!(
            (s.dictations, s.pasted, s.cancelled, s.dropped, s.failed),
            (4, 1, 1, 1, 1)
        );
        assert_eq!(
            s.avg_transcribe_ms,
            Some(200),
            "takes without a request do not count"
        );
        assert_eq!(s.avg_refine_ms, Some(500));
        assert_eq!(s.window, STATS_WINDOW);
    }

    #[test]
    fn mean_covers_only_the_last_window() {
        let mut r = RunningStats::default();
        for _ in 0..STATS_WINDOW {
            r.add(&d("pasted", Some(1000), None));
        }
        let mut s = Stats::default();
        for _ in 0..STATS_WINDOW {
            s = r.add(&d("pasted", Some(100), None));
        }
        assert_eq!(s.avg_transcribe_ms, Some(100), "old values left the window");
        assert_eq!(s.dictations, 2 * STATS_WINDOW as u64);
    }

    #[test]
    fn trace_leaves_out_empty_fields() {
        let t = StageTrace {
            module: "refinement",
            outcome: "timeout",
            ms: 2500.0,
            ..StageTrace::default()
        };
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            serde_json::json!({"module": "refinement", "outcome": "timeout", "ms": 2500.0})
        );
    }
}
