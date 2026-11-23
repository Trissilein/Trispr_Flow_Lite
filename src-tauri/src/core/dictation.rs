//! The protocol of one take (`dictation_done`) and the running figures.
//! Pure data built by `pipeline::Machine`. Texts never go into the log.
//! Field meanings: docs/ARCHITECTURE.md, "Events".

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// What the stage ran with, e.g. the preset "Summary (rewrite)".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// For `rejected`: the discarded proposal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// `Module::silent_stage`: its time is not refinement time.
    #[serde(skip)]
    pub silent: bool,
}

/// One take from key press to its end, whatever the end was.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Dictation {
    /// `id` of its `text_ready` and `pasted`; `None` without a text.
    pub id: Option<u64>,
    pub at_ms: u64,
    /// Key held (or toggle on), without pre-roll and grace.
    pub take_ms: u64,
    pub language: Option<String>,
    pub raw: Option<String>,
    pub cleaned: Option<String>,
    pub text: Option<String>,
    pub stages: Vec<StageTrace>,
    pub transcribe_ms: Option<u64>,
    pub refine_ms: Option<u64>,
    pub whisper_model: Option<String>,
    pub engine_restarts: u32,
    /// `pasted`, `cancelled`, `dropped` or `failed`.
    pub outcome: &'static str,
    pub reason: Option<String>,
    /// Running figures including this dictation.
    pub stats: Stats,
}

impl Dictation {
    /// Enough for the header flow, no dictated text: `raw` and `cleaned` shrink to "same or not".
    pub fn without_texts(&self) -> Self {
        let mut c = self.clone();
        let same = c.raw == c.cleaned;
        (c.raw, c.cleaned, c.text) = if same {
            (None, None, None)
        } else {
            (Some(String::new()), Some("*".into()), None)
        };
        for s in &mut c.stages {
            s.output = None;
        }
        c
    }
}

/// Counters and averages, as `get_status` and `dictation_done` report them.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Stats {
    pub dictations: u64,
    pub pasted: u64,
    pub dropped: u64,
    pub cancelled: u64,
    pub failed: u64,
    pub engine_restarts: u64,
    /// Means over the last `window` transcriptions and refinements.
    pub avg_transcribe_ms: Option<u64>,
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

    #[test]
    fn header_copy_has_no_text() {
        let mut d = Dictation {
            raw: Some("a b".into()),
            cleaned: Some("A b.".into()),
            text: Some("A b.".into()),
            ..Dictation::default()
        };
        d.stages.push(StageTrace {
            module: "refinement",
            output: Some("secret".into()),
            ..StageTrace::default()
        });
        let c = d.without_texts();
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("a b") && !json.contains("A b.") && !json.contains("secret"));
        assert_ne!(c.raw, c.cleaned, "the cleanup still counts as a change");
        let same = Dictation {
            raw: Some("x".into()),
            cleaned: Some("x".into()),
            ..Dictation::default()
        };
        assert_eq!(same.without_texts().raw, same.without_texts().cleaned);
    }
}
