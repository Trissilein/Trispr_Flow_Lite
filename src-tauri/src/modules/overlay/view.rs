//! What the overlay shows. Pure: events in, one `View` out, no window, no clock
//! of its own (the caller passes `now`), so every rule is tested without a desktop.
//!
//! Priority: busy pipeline state, then move mode, then a short flash (dropped
//! take or error), then the idle dot (only when "show when idle" is on), then
//! nothing. Flashes wait for the pipeline to be idle: the pipeline publishes
//! `Dropped` and `Error` while still in the old state.
//!
//! Two presets: `compact` (one pill) and `live` (while recording, a card with
//! the running text from `partial` events). Without text the live preset
//! looks like the compact one: no empty box. The card grows in whole lines
//! and never shrinks during a take, so the window does not jump.

use crate::core::events::Event;
use crate::core::pipeline::PipelineState;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const DROPPED_FLASH: Duration = Duration::from_millis(1500);
pub const ERROR_FLASH: Duration = Duration::from_millis(4000);
/// An error that fits this many characters is one line ("Microphone: no device").
const ERROR_ONE_LINE: usize = 48;
/// Longer ones become a card: a title and the message on up to two lines.
const ERROR_DETAIL_CHARS: usize = 104;
const ERROR_CARD_W: f64 = 360.0;
const ERROR_MAX_LINES: usize = 2;

pub const LIVE_MIN: u32 = 240;
pub const LIVE_MAX: u32 = 640;
pub const LIVE_DEFAULT: u32 = 360;
const LIVE_MAX_LINES: usize = 3;
/// Only the end of a long preview is kept; the page scrolls to the end anyway.
const PREVIEW_KEEP_CHARS: usize = 320;

// Layout, logical pixels. Segoe UI at 12 px measures about 5.3 px per
// character; 5.5 to 5.6 leaves room for wider fonts (measured 2026-11-21).
const HEAD: f64 = 32.0;
const LINE: f64 = 16.0;
const CARD_PAD_BOTTOM: f64 = 8.0;
const CARD_PAD_X: f64 = 26.0;
const CHAR: f64 = 5.6;
const WRAP_CHAR: f64 = 5.5;
const FIXED: f64 = 44.0;
const GRIP: f64 = 14.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    #[default]
    Compact,
    Live,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub show_idle: bool,
    pub preset: Preset,
    /// Logical px, always inside `LIVE_MIN..=LIVE_MAX`.
    pub live_width: u32,
}

impl Options {
    pub fn new(show_idle: bool, preset: Preset, live_width: u32) -> Self {
        Self {
            show_idle,
            preset,
            live_width: live_width.clamp(LIVE_MIN, LIVE_MAX),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Hidden,
    Idle,
    Recording,
    Transcribing,
    Refining,
    Dropped,
    Error,
    /// "Move overlay" from the settings: a visible, draggable pill.
    Move,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub kind: Kind,
    pub text: String,
    /// Second block under the header (live text, error detail); empty = none.
    pub preview: String,
    /// Lines reserved for `preview`, 0 when there is none.
    pub lines: u8,
    /// Takes mouse input (drag). Everything else is click-through.
    pub interactive: bool,
    /// Window size in logical pixels. The pill fills the window, so there is
    /// no transparent margin that would swallow clicks.
    pub w: f64,
    pub h: f64,
}

impl View {
    fn make(kind: Kind, text: &str, preview: &str, lines: usize, live_width: u32) -> Self {
        let chars = |s: &str| (s.chars().count() as f64 * CHAR).ceil();
        let card_h = HEAD + lines as f64 * LINE + CARD_PAD_BOTTOM;
        let (w, h) = match kind {
            Kind::Hidden | Kind::Idle => (52.0, HEAD),
            // + gap and the 48 px meter
            Kind::Recording if lines > 0 => (f64::from(live_width), card_h),
            Kind::Recording => (FIXED + chars(text) + 56.0, HEAD),
            // + gap and the Done button
            Kind::Move if lines > 0 => (f64::from(live_width), card_h),
            Kind::Move => (FIXED + GRIP + chars(text) + 60.0, HEAD),
            Kind::Error if lines > 0 => (ERROR_CARD_W, card_h),
            _ => ((FIXED + chars(text)).clamp(96.0, 440.0), HEAD),
        };
        Self {
            kind,
            text: text.into(),
            preview: preview.into(),
            lines: lines as u8,
            interactive: matches!(kind, Kind::Idle | Kind::Move),
            w,
            h,
        }
    }

    fn simple(kind: Kind, text: &str) -> Self {
        Self::make(kind, text, "", 0, LIVE_DEFAULT)
    }

    pub fn hidden() -> Self {
        Self::simple(Kind::Hidden, "")
    }

    pub fn visible(&self) -> bool {
        self.kind != Kind::Hidden
    }

    pub fn size(&self) -> (f64, f64) {
        (self.w, self.h)
    }
}

/// How many lines `text` needs at `width` px: greedy word wrap with the
/// estimated character width. Words longer than a line are split.
pub fn wrap_lines(text: &str, width: f64) -> usize {
    let per_line = (((width - CARD_PAD_X) / WRAP_CHAR).floor() as usize).max(8);
    let mut lines = 1;
    let mut used = 0;
    for word in text.split_whitespace() {
        let mut len = word.chars().count();
        while len > per_line {
            if used > 0 {
                lines += 1;
            }
            lines += (len - 1) / per_line;
            len = (len - 1) % per_line + 1;
            used = 0;
        }
        if used == 0 {
            used = len;
        } else if used + 1 + len <= per_line {
            used += 1 + len;
        } else {
            lines += 1;
            used = len;
        }
    }
    lines
}

#[derive(Clone, Debug)]
struct Flash {
    kind: Kind,
    text: String,
    preview: String,
    lines: usize,
    duration: Duration,
    /// Set when the flash first becomes visible.
    until: Option<Instant>,
}

pub struct Model {
    state: PipelineState,
    /// Last busy look, kept while the state is `Pasting`.
    busy: Kind,
    opts: Options,
    move_mode: bool,
    flash: Option<Flash>,
    /// Preview of the running take and the most lines it has needed so far.
    partial: String,
    lines_seen: usize,
}

impl Model {
    pub fn new(opts: Options) -> Self {
        Self {
            state: PipelineState::Idle,
            busy: Kind::Transcribing,
            opts,
            move_mode: false,
            flash: None,
            partial: String::new(),
            lines_seen: 0,
        }
    }

    pub fn set_options(&mut self, opts: Options) {
        self.opts = opts;
    }

    pub fn set_move_mode(&mut self, on: bool) {
        self.move_mode = on;
    }

    #[cfg(test)]
    pub fn move_mode(&self) -> bool {
        self.move_mode
    }

    pub fn on_event(&mut self, event: &Event, now: Instant) {
        match event {
            Event::StateChanged { state } => {
                self.state = *state;
                self.partial.clear();
                self.lines_seen = 0;
                match state {
                    PipelineState::Recording => {
                        // A new take replaces the last message and any move mode.
                        self.flash = None;
                        self.move_mode = false;
                    }
                    PipelineState::Transcribing => self.busy = Kind::Transcribing,
                    PipelineState::Refining => self.busy = Kind::Refining,
                    _ => {}
                }
            }
            Event::Partial { text } if self.state == PipelineState::Recording => {
                self.partial = tail(text, PREVIEW_KEEP_CHARS);
                let need = wrap_lines(&self.partial, f64::from(self.opts.live_width));
                self.lines_seen = self.lines_seen.max(need.min(LIVE_MAX_LINES));
            }
            Event::Dropped { reason } => {
                self.flash = Some(Flash {
                    kind: Kind::Dropped,
                    text: dropped_text(reason).into(),
                    preview: String::new(),
                    lines: 0,
                    duration: DROPPED_FLASH,
                    until: None,
                });
            }
            Event::Error { stage, message } => {
                self.flash = Some(error_flash(stage, message));
            }
            _ => {}
        }
        self.arm_flash(now);
    }

    /// Start the flash clock the moment the flash can be seen.
    fn arm_flash(&mut self, now: Instant) {
        if self.state == PipelineState::Idle {
            if let Some(f) = self.flash.as_mut().filter(|f| f.until.is_none()) {
                f.until = Some(now + f.duration);
            }
        }
    }

    /// Drop an expired flash.
    pub fn tick(&mut self, now: Instant) {
        if self
            .flash
            .as_ref()
            .and_then(|f| f.until)
            .is_some_and(|t| t <= now)
        {
            self.flash = None;
        }
    }

    /// When `tick` next has work; `None` means the model needs no timer.
    pub fn deadline(&self) -> Option<Instant> {
        self.flash.as_ref().and_then(|f| f.until)
    }

    pub fn view(&self) -> View {
        let w = self.opts.live_width;
        match self.state {
            PipelineState::Recording => {
                let live = self.opts.preset == Preset::Live && !self.partial.trim().is_empty();
                return if live {
                    View::make(
                        Kind::Recording,
                        "Recording",
                        &self.partial,
                        self.lines_seen.max(1),
                        w,
                    )
                } else {
                    View::simple(Kind::Recording, "Recording")
                };
            }
            PipelineState::Transcribing => return busy_view(Kind::Transcribing),
            PipelineState::Refining => return busy_view(Kind::Refining),
            PipelineState::Pasting => return busy_view(self.busy),
            PipelineState::Idle => {}
        }
        if self.move_mode {
            return if self.opts.preset == Preset::Live {
                View::make(
                    Kind::Move,
                    "Drag to move",
                    "Drag the right edge to change the width.",
                    2,
                    w,
                )
            } else {
                View::simple(Kind::Move, "Drag to move")
            };
        }
        if let Some(f) = &self.flash {
            return View::make(f.kind, &f.text, &f.preview, f.lines, w);
        }
        if self.opts.show_idle {
            return View::simple(Kind::Idle, "");
        }
        View::hidden()
    }
}

fn busy_view(kind: Kind) -> View {
    View::simple(
        kind,
        if kind == Kind::Refining {
            "Refining"
        } else {
            "Transcribing"
        },
    )
}

fn dropped_text(reason: &str) -> &'static str {
    match reason {
        "too_short" => "Too short",
        "cancelled" => "Cancelled",
        "empty" => "Nothing heard",
        "silence" => "No speech",
        "hallucination" => "Ignored",
        _ => "Nothing pasted",
    }
}

/// The last `max` characters of `text`, from a word start when there is one.
fn tail(text: &str, max: usize) -> String {
    let text = text.trim();
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let cut: String = text.chars().skip(n - max).collect();
    match cut.split_once(char::is_whitespace) {
        Some((_, rest)) => rest.trim_start().to_string(),
        None => cut,
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut_at(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Short errors are one line ("Microphone: no input device"). Long ones get a
/// title ("Transcription error") and the message on up to two lines, cut with
/// an ellipsis. A tooltip would need the mouse, and the overlay is
/// click-through, so nothing is hidden behind one.
fn error_flash(stage: &str, message: &str) -> Flash {
    let mut stage = stage.trim().to_string();
    if let Some(first) = stage.get(..1) {
        stage = first.to_uppercase() + &stage[1..];
    }
    let flat = collapse(message);
    let one = if stage.is_empty() {
        flat.clone()
    } else {
        format!("{stage}: {flat}")
    };
    if one.chars().count() <= ERROR_ONE_LINE {
        return Flash {
            kind: Kind::Error,
            text: one,
            preview: String::new(),
            lines: 0,
            duration: ERROR_FLASH,
            until: None,
        };
    }
    let detail = cut_at(&flat, ERROR_DETAIL_CHARS);
    let lines = wrap_lines(&detail, ERROR_CARD_W).clamp(1, ERROR_MAX_LINES);
    Flash {
        kind: Kind::Error,
        text: if stage.is_empty() {
            "Error".into()
        } else {
            format!("{stage} error")
        },
        preview: detail,
        lines,
        duration: ERROR_FLASH,
        until: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPACT: Options = Options {
        show_idle: false,
        preset: Preset::Compact,
        live_width: LIVE_DEFAULT,
    };
    const LIVE: Options = Options {
        show_idle: false,
        preset: Preset::Live,
        live_width: LIVE_DEFAULT,
    };

    fn state(m: &mut Model, s: PipelineState, now: Instant) {
        m.on_event(&Event::StateChanged { state: s }, now);
    }

    fn partial(m: &mut Model, text: &str, now: Instant) {
        m.on_event(&Event::Partial { text: text.into() }, now);
    }

    #[test]
    fn idle_is_hidden_unless_asked() {
        let mut m = Model::new(COMPACT);
        assert_eq!(m.view(), View::hidden());
        assert!(!m.view().visible());
        m.set_options(Options::new(true, Preset::Compact, LIVE_DEFAULT));
        assert_eq!(m.view().kind, Kind::Idle);
        assert!(m.view().interactive);
        assert_eq!(m.deadline(), None, "idle needs no timer");
    }

    #[test]
    fn follows_the_pipeline() {
        let now = Instant::now();
        let mut m = Model::new(COMPACT);
        state(&mut m, PipelineState::Recording, now);
        assert_eq!(m.view().kind, Kind::Recording);
        assert!(!m.view().interactive, "active states are click-through");
        state(&mut m, PipelineState::Transcribing, now);
        assert_eq!(m.view().kind, Kind::Transcribing);
        state(&mut m, PipelineState::Refining, now);
        assert_eq!(m.view().kind, Kind::Refining);
        state(&mut m, PipelineState::Pasting, now);
        assert_eq!(m.view().kind, Kind::Refining, "pasting keeps the last look");
        state(&mut m, PipelineState::Idle, now);
        assert_eq!(m.view(), View::hidden());
        assert_eq!(m.deadline(), None);
    }

    #[test]
    fn pasting_without_refinement_looks_like_transcribing() {
        let now = Instant::now();
        let mut m = Model::new(COMPACT);
        state(&mut m, PipelineState::Transcribing, now);
        state(&mut m, PipelineState::Pasting, now);
        assert_eq!(m.view().kind, Kind::Transcribing);
    }

    #[test]
    fn dropped_flash_waits_for_idle_then_expires() {
        let t0 = Instant::now();
        let mut m = Model::new(COMPACT);
        state(&mut m, PipelineState::Recording, t0);
        m.on_event(
            &Event::Dropped {
                reason: "too_short".into(),
            },
            t0,
        );
        // Still recording: no clock yet, recording look wins.
        assert_eq!(m.deadline(), None);
        assert_eq!(m.view().kind, Kind::Recording);
        let t1 = t0 + Duration::from_millis(10);
        state(&mut m, PipelineState::Idle, t1);
        let v = m.view();
        assert_eq!((v.kind, v.text.as_str()), (Kind::Dropped, "Too short"));
        assert!(!v.interactive);
        assert_eq!(m.deadline(), Some(t1 + DROPPED_FLASH));
        m.tick(t1 + DROPPED_FLASH - Duration::from_millis(1));
        assert_eq!(m.view().kind, Kind::Dropped);
        m.tick(t1 + DROPPED_FLASH);
        assert_eq!(m.view(), View::hidden());
        assert_eq!(m.deadline(), None);
    }

    #[test]
    fn cancelled_is_a_quiet_message() {
        let t0 = Instant::now();
        let mut m = Model::new(LIVE);
        state(&mut m, PipelineState::Recording, t0);
        partial(&mut m, "half a sentence", t0);
        m.on_event(
            &Event::Dropped {
                reason: "cancelled".into(),
            },
            t0,
        );
        state(&mut m, PipelineState::Idle, t0);
        let v = m.view();
        assert_eq!((v.kind, v.text.as_str()), (Kind::Dropped, "Cancelled"));
        assert_eq!(v.lines, 0, "the live text is gone with the take");
        assert!(v.preview.is_empty());
        assert_eq!(m.deadline(), Some(t0 + DROPPED_FLASH));
    }

    #[test]
    fn flash_falls_back_to_idle_dot() {
        let t0 = Instant::now();
        let mut m = Model::new(Options::new(true, Preset::Compact, LIVE_DEFAULT));
        m.on_event(
            &Event::Dropped {
                reason: "silence".into(),
            },
            t0,
        );
        assert_eq!(m.view().text, "No speech");
        m.tick(t0 + DROPPED_FLASH);
        assert_eq!(m.view().kind, Kind::Idle);
    }

    #[test]
    fn new_take_clears_the_flash() {
        let t0 = Instant::now();
        let mut m = Model::new(COMPACT);
        m.on_event(
            &Event::Error {
                stage: "paste".into(),
                message: "nope".into(),
            },
            t0,
        );
        assert_eq!(m.view().kind, Kind::Error);
        state(&mut m, PipelineState::Recording, t0);
        state(&mut m, PipelineState::Idle, t0);
        assert_eq!(m.view(), View::hidden());
        assert_eq!(m.deadline(), None);
    }

    #[test]
    fn short_error_is_one_line() {
        let f = error_flash("microphone", "no input\n device  found");
        assert_eq!(f.text, "Microphone: no input device found");
        assert_eq!((f.lines, f.preview.as_str()), (0, ""));
        assert_eq!(error_flash("", "plain").text, "plain");
    }

    #[test]
    fn long_error_is_a_title_and_two_lines() {
        let t0 = Instant::now();
        let mut m = Model::new(COMPACT);
        let msg =
            "The speech engine is missing. Set the engine folder in the settings, then try again.";
        m.on_event(
            &Event::Error {
                stage: "transcription".into(),
                message: msg.into(),
            },
            t0,
        );
        let v = m.view();
        assert_eq!(v.text, "Transcription error");
        assert_eq!(v.preview, msg, "short enough: nothing cut");
        assert_eq!(v.lines, 2);
        assert_eq!(v.size(), (360.0, 32.0 + 2.0 * 16.0 + 8.0));
        assert!(!v.interactive);
    }

    #[test]
    fn very_long_error_is_cut_with_an_ellipsis() {
        let f = error_flash("engine", &"word ".repeat(100));
        assert_eq!(f.preview.chars().count(), ERROR_DETAIL_CHARS);
        assert!(f.preview.ends_with('…'));
        assert_eq!(f.lines, 2, "never more than two lines");
        let g = error_flash("", &"x".repeat(300));
        assert_eq!(g.text, "Error");
        assert_eq!(g.preview.chars().count(), ERROR_DETAIL_CHARS);
    }

    #[test]
    fn dropped_reasons_have_words() {
        for (r, t) in [
            ("too_short", "Too short"),
            ("cancelled", "Cancelled"),
            ("empty", "Nothing heard"),
            ("silence", "No speech"),
            ("hallucination", "Ignored"),
            ("something_new", "Nothing pasted"),
        ] {
            assert_eq!(dropped_text(r), t);
        }
    }

    #[test]
    fn move_mode_shows_a_draggable_pill_and_ends_with_a_take() {
        let t0 = Instant::now();
        let mut m = Model::new(COMPACT);
        m.set_move_mode(true);
        let v = m.view();
        assert_eq!(v.kind, Kind::Move);
        assert!(v.interactive);
        state(&mut m, PipelineState::Recording, t0);
        assert_eq!(m.view().kind, Kind::Recording);
        state(&mut m, PipelineState::Idle, t0);
        assert!(!m.move_mode());
        assert_eq!(m.view(), View::hidden());
    }

    #[test]
    fn live_move_mode_is_a_card_with_the_saved_width() {
        let mut m = Model::new(Options::new(false, Preset::Live, 500));
        m.set_move_mode(true);
        let v = m.view();
        assert_eq!(v.kind, Kind::Move);
        assert_eq!(v.size(), (500.0, 72.0));
        assert!(v.interactive);
    }

    #[test]
    fn sizes_fit_the_text_and_stay_in_bounds() {
        let t0 = Instant::now();
        let mut m = Model::new(Options::new(true, Preset::Compact, LIVE_DEFAULT));
        assert_eq!(m.view().size(), (52.0, 32.0));
        state(&mut m, PipelineState::Recording, t0);
        let rec = m.view().size().0;
        state(&mut m, PipelineState::Transcribing, t0);
        let tr = m.view().size().0;
        assert!(rec > tr && rec < 200.0, "recording {rec}");
        assert!(tr > 100.0 && tr < 160.0, "transcribing {tr}");
        let short = View::simple(Kind::Dropped, "No").size().0;
        assert_eq!(short, 96.0, "never narrower than 96");
    }

    // ---- live preset

    #[test]
    fn compact_preset_ignores_partial_text() {
        let t0 = Instant::now();
        let mut m = Model::new(COMPACT);
        state(&mut m, PipelineState::Recording, t0);
        partial(&mut m, "hello there", t0);
        let v = m.view();
        assert_eq!((v.lines, v.preview.as_str()), (0, ""));
        assert_eq!(v.size().1, 32.0);
    }

    #[test]
    fn live_preset_without_text_is_the_compact_pill() {
        let t0 = Instant::now();
        let mut m = Model::new(LIVE);
        state(&mut m, PipelineState::Recording, t0);
        let v = m.view();
        assert_eq!(
            v,
            View::simple(Kind::Recording, "Recording"),
            "no empty box"
        );
        partial(&mut m, "   ", t0);
        assert_eq!(m.view().lines, 0, "blank text is no text");
    }

    #[test]
    fn live_preset_grows_in_lines_and_never_shrinks() {
        let t0 = Instant::now();
        let mut m = Model::new(LIVE);
        state(&mut m, PipelineState::Recording, t0);
        partial(&mut m, "hello", t0);
        let v = m.view();
        assert_eq!(
            (v.kind, v.lines, v.preview.as_str()),
            (Kind::Recording, 1, "hello")
        );
        assert_eq!(v.size(), (360.0, 32.0 + 16.0 + 8.0));
        let long = "the quick brown fox jumps over the lazy dog ".repeat(3);
        partial(&mut m, &long, t0);
        let two = m.view();
        assert!(two.lines >= 2, "{} lines", two.lines);
        assert!(two.size().1 > v.size().1);
        // the recogniser rewrites its guess to something short: the card keeps its height
        partial(&mut m, "the quick", t0);
        assert_eq!(m.view().lines, two.lines);
        assert_eq!(m.view().preview, "the quick");
    }

    #[test]
    fn live_preset_stops_at_three_lines_and_keeps_the_end() {
        let t0 = Instant::now();
        let mut m = Model::new(LIVE);
        state(&mut m, PipelineState::Recording, t0);
        let words: Vec<String> = (0..200).map(|i| format!("word{i}")).collect();
        partial(&mut m, &words.join(" "), t0);
        let v = m.view();
        assert_eq!(v.lines, 3);
        assert_eq!(v.size().1, 32.0 + 3.0 * 16.0 + 8.0);
        assert!(v.preview.ends_with("word199"), "newest text kept");
        assert!(v.preview.starts_with("word"), "cut at a word start");
        assert!(v.preview.chars().count() <= PREVIEW_KEEP_CHARS);
    }

    #[test]
    fn partial_text_belongs_to_one_take() {
        let t0 = Instant::now();
        let mut m = Model::new(LIVE);
        // a late partial after the take ended is ignored
        partial(&mut m, "late", t0);
        state(&mut m, PipelineState::Recording, t0);
        assert_eq!(m.view().lines, 0);
        partial(&mut m, "first take", t0);
        assert_eq!(m.view().lines, 1);
        state(&mut m, PipelineState::Transcribing, t0);
        assert_eq!(m.view().kind, Kind::Transcribing);
        assert_eq!(m.view().lines, 0, "card is gone after the key is released");
        state(&mut m, PipelineState::Idle, t0);
        state(&mut m, PipelineState::Recording, t0);
        assert_eq!(m.view().lines, 0, "next take starts clean");
    }

    #[test]
    fn live_width_is_clamped_and_sets_the_window() {
        let t0 = Instant::now();
        assert_eq!(Options::new(false, Preset::Live, 10).live_width, LIVE_MIN);
        assert_eq!(Options::new(false, Preset::Live, 5000).live_width, LIVE_MAX);
        let mut m = Model::new(Options::new(false, Preset::Live, 480));
        state(&mut m, PipelineState::Recording, t0);
        partial(&mut m, "hi", t0);
        assert_eq!(m.view().size().0, 480.0);
        // narrower window wraps earlier
        let mut n = Model::new(Options::new(false, Preset::Live, LIVE_MIN));
        state(&mut n, PipelineState::Recording, t0);
        let text = "one two three four five six seven eight nine ten eleven twelve";
        partial(&mut m, text, t0);
        partial(&mut n, text, t0);
        assert!(n.view().lines > m.view().lines);
    }

    #[test]
    fn wrap_estimate() {
        assert_eq!(wrap_lines("", 360.0), 1);
        assert_eq!(wrap_lines("short", 360.0), 1);
        // 360 px: (360 - 26) / 5.5 = 60 characters per line
        let sixty = "a".repeat(60);
        assert_eq!(wrap_lines(&sixty, 360.0), 1);
        assert_eq!(wrap_lines(&format!("{sixty} b"), 360.0), 2);
        assert_eq!(wrap_lines(&"x".repeat(130), 360.0), 3, "long word is split");
        assert_eq!(wrap_lines(&format!("{sixty}{sixty}"), 360.0), 2);
    }

    #[test]
    fn tail_keeps_the_end() {
        assert_eq!(tail(" hello ", 10), "hello");
        assert_eq!(tail("aaa bbb ccc ddd", 9), "ccc ddd");
        assert_eq!(tail("abcdefghij", 4), "ghij");
    }

    #[test]
    fn serializes_for_the_frontend() {
        let v = serde_json::to_value(View::simple(Kind::Recording, "Recording")).unwrap();
        assert_eq!(v["kind"], "recording");
        assert_eq!(v["text"], "Recording");
        assert_eq!(v["interactive"], false);
        assert_eq!(v["lines"], 0);
        assert_eq!(v["preview"], "");
    }
}
