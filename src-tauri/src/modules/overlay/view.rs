//! What the overlay shows. Pure: events in, one `View` out, no window, no clock
//! of its own (the caller passes `now`), so every rule is tested without a desktop.
//!
//! Priority: busy pipeline state, then move mode, then a short flash (dropped
//! take, error, a paste held back or done by itself), then a dictation that waits
//! for a text field (with its countdown), then the idle dot (only when "show when idle" is on), then
//! nothing. Flashes wait for the pipeline to be idle: the pipeline publishes
//! `Dropped` and `Error` while still in the old state.
//!
//! Three styles. `card`: one pill; with the live transcript on, a card with
//! the running text from `partial` events while recording (without text no
//! empty box; it grows in whole lines and never shrinks during a take).
//! `dot` and `bar`: only a meter (the old app's HAL and KITT), no capsule; the
//! window is a fixed box so the meter can follow the level inside it without
//! resizing the window. A grey line under the meter carries live text, a short
//! message (dropped take, error) or the move hint.

use super::cue::{self, Alert};
use crate::core::events::Event;
use crate::core::pipeline::PipelineState;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const DROPPED_FLASH: Duration = Duration::from_millis(1500);
pub const ERROR_FLASH: Duration = Duration::from_millis(4000);
/// No text field (stage 1) and "Pasted into ..." (stage 2): long enough to read the window and the first words.
pub const HELD_FLASH: Duration = Duration::from_millis(5000);
pub const PASTED_FLASH: Duration = Duration::from_millis(3500);
/// The first words of the dictation under such a message: this many characters, cut at a word.
const HEAD_CHARS: usize = 70;
/// An error that fits this many characters is one line ("Microphone: no device").
const ERROR_ONE_LINE: usize = 48;
/// Longer ones become a card: a title and the message on up to two lines.
const ERROR_DETAIL_CHARS: usize = 104;
const ERROR_CARD_W: f64 = 360.0;
const ERROR_MAX_LINES: usize = 2;
/// Short messages under a meter (dropped take, error). Live text is cut by the page, to the width.
const NOTE_CHARS: usize = 44;
/// The grey line is 24 px tall and sits 6 px under the meter's bottom edge, which never moves
/// with the level (overlay.css): the dot and the bar grow around their centre.
const NOTE_LINE: f64 = 24.0;
const NOTE_GAP: f64 = 6.0;
/// In move mode the anchor snaps to the horizontal centre within this many percent.
pub const SNAP_PCT: f64 = 2.0;
/// The idle marker is always this faint, whatever the slider says (old app: 0.97 active, 0.1 idle).
const IDLE_OPACITY: f64 = 0.2;
/// The card holds text, so it stays readable: active at least this opaque. Idle it follows the slider at
/// this share (90 % gives the 50 % it always had), never under `IDLE_OPACITY`. Measured in 0.4.0: the
/// whole card faded evenly, but idle ignored the slider and active never went under 60 % (R7).
const CARD_MIN_OPACITY: f64 = 0.6;
const CARD_IDLE_SHARE: f64 = 0.55;
/// Width of the plain card (no live text) once dragged in move mode, logical px; until then it fits its text.
pub const CARD_MIN: u32 = 160;
pub const CARD_MAX: u32 = 480;
pub const OPACITY_DEFAULT: u8 = 90;
pub const OPACITY_MIN: u8 = 20;
/// A sample (a setting being tuned) stays on screen this long after its last change.
pub const SAMPLE_FOR: Duration = Duration::from_secs(1);
const SAMPLE_TEXT: &str = "This is how the live text looks while you speak, and where it wraps. Every new word pushes the older ones out.";

pub const LIVE_MIN: u32 = 240;
pub const LIVE_MAX: u32 = 800;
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
pub enum Style {
    #[default]
    Card,
    Dot,
    Bar,
}

/// The fixed box of a meter style and the range its meter moves in, logical px.
/// Taken from the old app's defaults (state.rs: dot radius 16 to 64 = 32 to 128 px
/// wide, KITT width 20 to 700, height 13), except the idle dot: the brief wants
/// 10 to 20 px at rest, so it is 16 (the old page's own fallback, radius 8). The
/// box holds the largest meter and the refinement pulse (rings up to 1.2 times
/// their size, see overlay.css). It is click-through: the whole window ignores
/// the mouse, however wide it is.
///
/// `bottom` is the bottom edge of the largest meter, measured from the top of the box, so the grey line
/// under it never moves and never touches the meter. The dot grows around its centre, the bar around its
/// middle: the anchor is that centre at every level, and the idle marker sits on it.
struct Meter {
    w: f64,
    h: f64,
    min: f64,
    max: f64,
    bottom: f64,
    /// Centre of the meter at every size, from the top of the box.
    rest_y: f64,
}

/// Room under the dot for the refinement rings (56 px times 1.14, around the smallest dot)
/// and for the grey line (6 px gap, 24 px): the window keeps its height when the line appears.
const DOT: Meter = Meter {
    w: 136.0,
    h: 158.0,
    min: 16.0,
    max: 128.0,
    bottom: 128.0,
    rest_y: 64.0,
};
/// The bar is 13 px tall (CSS), centred in its box; `min` and `max` are its width.
const BAR: Meter = Meter {
    w: 708.0,
    h: 40.0,
    min: 20.0,
    max: 700.0,
    bottom: 26.5,
    rest_y: 20.0,
};
// The largest dot fits above its bottom edge, and the anchor is the centre every dot size shares.
const _: () = assert!(DOT.bottom >= DOT.max && DOT.rest_y == DOT.bottom - DOT.max / 2.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub show_idle: bool,
    pub style: Style,
    /// The live transcript module is on: the card shows its text, the meters a line of it.
    pub live: bool,
    /// Logical px, always inside `LIVE_MIN..=LIVE_MAX`.
    pub live_width: u32,
    /// Percent, `OPACITY_MIN..=100`, for every style; the idle marker shows at a share of it.
    pub opacity: u8,
    /// Plain card width, inside `CARD_MIN..=CARD_MAX`; `None` = fit the text.
    pub card_width: Option<u32>,
    /// What tells the user that something needs them; here only the bar flash matters.
    pub alert: Alert,
}

impl Options {
    pub fn new(show_idle: bool, style: Style, live: bool, live_width: u32) -> Self {
        Self {
            show_idle,
            style,
            live,
            live_width: live_width.clamp(LIVE_MIN, LIVE_MAX),
            opacity: OPACITY_DEFAULT,
            card_width: None,
            alert: Alert::default(),
        }
    }

    pub fn with_alert(self, alert: Alert) -> Self {
        Self { alert, ..self }
    }

    pub fn with_card_width(self, w: Option<u32>) -> Self {
        Self {
            card_width: w.map(|w| w.clamp(CARD_MIN, CARD_MAX)),
            ..self
        }
    }

    pub fn with_opacity(self, percent: u8) -> Self {
        Self {
            opacity: percent.clamp(OPACITY_MIN, 100),
            ..self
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
    /// No text field had the focus: the text was held back (stage 1).
    Held,
    /// The dictation waits for a text field, with a countdown (stage 2).
    Pending,
    /// The waiting dictation was pasted by itself.
    Pasted,
    /// "Move overlay" from the settings: a visible, draggable pill.
    Move,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub kind: Kind,
    pub style: Style,
    pub text: String,
    /// Second block under the header (live text, error detail); empty = none.
    /// Meters: the grey line under the meter.
    pub preview: String,
    /// Lines reserved for `preview`, 0 when there is none.
    pub lines: u8,
    /// Takes mouse input (drag). Everything else is click-through.
    pub interactive: bool,
    /// Window size in logical pixels. The card fills the window, so there is
    /// no transparent margin that would swallow clicks. A meter's window is a
    /// fixed box with transparent margin: click-through in every state but move.
    pub w: f64,
    pub h: f64,
    /// Meters: width (bar) or diameter (dot) range in px; 0 for the card.
    pub min: f64,
    pub max: f64,
    /// 0..1 for the whole overlay.
    pub opacity: f64,
    /// Move mode: the overlay is in the horizontal snap zone and will land in the centre.
    pub centred: bool,
    /// A sample: the meter stands at a fixed level.
    pub still: bool,
    /// Something needs the user and the alert style is the bar flash: the page flashes once when this turns on.
    pub alert: bool,
    /// The point of the window that sits on the anchor, logical px: the centre
    /// of the meter, or of the card (it grows to both sides).
    #[serde(skip)]
    pub origin: (f64, f64),
}

impl View {
    /// One view in any style. The card takes `preview`/`lines` as given; a
    /// meter takes `preview` as its one grey line.
    fn build(
        style: Style,
        kind: Kind,
        text: &str,
        preview: &str,
        lines: usize,
        live_width: u32,
    ) -> Self {
        match style {
            Style::Card => Self::card(kind, text, preview, lines, live_width),
            Style::Dot => Self::meter(&DOT, style, kind, text, preview, live_width),
            Style::Bar => Self::meter(&BAR, style, kind, text, preview, live_width),
        }
    }

    fn meter(m: &Meter, style: Style, kind: Kind, text: &str, note: &str, live_width: u32) -> Self {
        let has_note = !note.is_empty();
        let (w, h) = if has_note {
            (
                m.w.max(f64::from(live_width)),
                m.h.max(m.bottom + NOTE_GAP + NOTE_LINE),
            )
        } else {
            (m.w, m.h)
        };
        // The rest (kind, text, opacity, flags) is the card's.
        Self {
            style,
            preview: note.into(),
            lines: u8::from(has_note),
            // An error takes a click: it opens the settings where it is fixed.
            interactive: matches!(kind, Kind::Move | Kind::Error),
            w,
            h,
            min: m.min,
            max: m.max,
            origin: (w / 2.0, m.rest_y),
            ..Self::card(kind, text, "", 0, live_width)
        }
    }

    fn card(kind: Kind, text: &str, preview: &str, lines: usize, live_width: u32) -> Self {
        let chars = |s: &str| (s.chars().count() as f64 * CHAR).ceil();
        let card_h = HEAD + lines as f64 * LINE + CARD_PAD_BOTTOM;
        let (w, h) = match kind {
            Kind::Hidden | Kind::Idle => (52.0, HEAD),
            // + gap and the 48 px meter
            Kind::Recording if lines > 0 => (f64::from(live_width), card_h),
            Kind::Recording => (FIXED + chars(text) + 56.0, HEAD),
            // + gap and the Done button
            Kind::Move if lines > 0 => (f64::from(live_width), card_h),
            Kind::Move => (FIXED + GRIP + chars(text) + 76.0, HEAD),
            Kind::Error | Kind::Held | Kind::Pending | Kind::Pasted if lines > 0 => {
                (ERROR_CARD_W, card_h)
            }
            _ => ((FIXED + chars(text)).clamp(96.0, 440.0), HEAD),
        };
        // The grip (drag handle) shows where the card can be dragged and moves the dot.
        let grip = matches!(kind, Kind::Idle | Kind::Move);
        Self {
            kind,
            style: Style::Card,
            text: text.into(),
            preview: preview.into(),
            lines: lines as u8,
            interactive: grip || kind == Kind::Error,
            w,
            h,
            min: 0.0,
            max: 0.0,
            opacity: f64::from(OPACITY_DEFAULT) / 100.0,
            centred: false,
            still: false,
            alert: false,
            origin: (w / 2.0, HEAD / 2.0),
        }
    }

    fn simple(kind: Kind, text: &str) -> Self {
        Self::card(kind, text, "", 0, LIVE_DEFAULT)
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
    /// The whole message in one short line, for the meter styles.
    short: String,
    duration: Duration,
    /// Set when the flash first becomes visible.
    until: Option<Instant>,
    /// It calls for the user (`cue::needs_user`): the bar flashes with it.
    attention: bool,
}

impl Flash {
    /// A message with the first words of the dictation under it (the card; a meter shows `short` alone).
    fn message(kind: Kind, text: &str, short: &str, head: &str, duration: Duration) -> Self {
        let lines = if head.is_empty() {
            0
        } else {
            wrap_lines(head, ERROR_CARD_W).clamp(1, ERROR_MAX_LINES)
        };
        Self {
            preview: head.into(),
            lines,
            short: cut_at(short, NOTE_CHARS),
            ..Self::line(kind, text, duration)
        }
    }

    /// A message of one line, the same in every style.
    fn line(kind: Kind, text: &str, duration: Duration) -> Self {
        Self {
            kind,
            text: text.into(),
            preview: String::new(),
            lines: 0,
            short: text.into(),
            duration,
            until: None,
            attention: false,
        }
    }
}

pub struct Model {
    state: PipelineState,
    /// Last busy look, kept while the state is `Pasting`.
    busy: Kind,
    opts: Options,
    move_mode: bool,
    centred: bool,
    /// The right-click menu is open: the card shows at full opacity.
    menu: bool,
    /// A setting being tuned: what to show, until when, and the opacity being tried (not saved yet).
    sample: Option<(Kind, Instant, Option<u8>)>,
    flash: Option<Flash>,
    /// A dictation waits for a text field until then (the countdown is `secs`), unless it is over earlier.
    waiting: Option<(Instant, u64)>,
    /// The first words of the last dictation, for the messages about its paste.
    head: String,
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
            centred: false,
            menu: false,
            sample: None,
            flash: None,
            waiting: None,
            head: String::new(),
            partial: String::new(),
            lines_seen: 0,
        }
    }

    pub fn set_options(&mut self, opts: Options) {
        self.opts = opts;
    }

    pub fn set_move_mode(&mut self, on: bool) {
        self.move_mode = on;
        self.centred = false;
        self.sample = None;
    }

    /// Show the look of a take (`Recording` or `Refining`) until `SAMPLE_FOR` after the last call, at `opacity`
    /// if given. The opacity belongs to the sample: it ends with it, whether or not the setting gets saved. Only between takes.
    pub fn preview(&mut self, kind: Kind, opacity: Option<u8>, now: Instant) {
        if self.state == PipelineState::Idle {
            self.sample = Some((kind, now + SAMPLE_FOR, opacity));
        }
    }

    /// A dictation waits for a text field.
    pub fn waiting(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn on_event(&mut self, event: &Event, now: Instant) {
        let attention = cue::needs_user(event, self.waiting());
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
                        self.sample = None;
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
                let flash = Flash::line(Kind::Dropped, dropped_text(reason), DROPPED_FLASH);
                self.flash = Some(flash);
            }
            Event::TextReady { text, .. } => self.head = head_of(text),
            // While a text waits for a field the countdown says it; the message is for the other case.
            Event::PasteHeld { hotkey } if self.waiting.is_none() => {
                let text = format!("No text field · {hotkey} pastes it");
                let flash = Flash::message(Kind::Held, &text, &text, &self.head, HELD_FLASH);
                self.flash = Some(flash);
            }
            Event::PendingPaste { until_ms } => {
                let left = Duration::from_millis(until_ms.saturating_sub(crate::core::unix_ms()));
                self.waiting = Some((now + left, countdown(left)));
                self.flash = None;
            }
            Event::PendingEnded { reason, window } => {
                self.waiting = None;
                self.flash = match reason.as_str() {
                    "pasted" => {
                        let title = cut_at(window.as_deref().unwrap_or("the window"), 32);
                        let text = format!("Pasted into {title}");
                        let flash =
                            Flash::message(Kind::Pasted, &text, &text, &self.head, PASTED_FLASH);
                        Some(flash)
                    }
                    "timeout" => Some(Flash::line(
                        Kind::Dropped,
                        "Not pasted: timed out",
                        DROPPED_FLASH,
                    )),
                    "cancelled" => Some(Flash::line(Kind::Dropped, "Cancelled", DROPPED_FLASH)),
                    _ => None,
                };
            }
            Event::Error { stage, message } => {
                self.flash = Some(error_flash(stage, message));
            }
            _ => {}
        }
        if let Some(f) = self.flash.as_mut().filter(|_| attention) {
            f.attention = true;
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

    /// Drop an expired flash or sample, and count the waiting text down.
    pub fn tick(&mut self, now: Instant) {
        if let Some((until, secs)) = &mut self.waiting {
            *secs = countdown(until.saturating_duration_since(now));
        }
        if self.waiting.is_some_and(|(until, _)| until <= now) {
            self.waiting = None;
        }
        if self.sample.is_some_and(|(_, t, _)| t <= now) {
            self.sample = None;
        }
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
        let flash = self.flash.as_ref().and_then(|f| f.until);
        // The countdown changes when a whole second has passed: that is the only timer, and only while waiting.
        let second = self
            .waiting
            .map(|(until, secs)| until - Duration::from_secs(secs.saturating_sub(1)));
        flash
            .into_iter()
            .chain(second)
            .chain(self.sample.map(|(_, t, _)| t))
            .min()
    }

    /// Move mode: whether the window is in the snap zone (the worker measures it while dragged).
    pub fn set_centred(&mut self, on: bool) {
        self.centred = on;
    }

    pub fn set_menu(&mut self, open: bool) {
        self.menu = open;
    }

    pub fn view(&self) -> View {
        let mut v = self.look();
        if v.visible() {
            let tried = self.sample.and_then(|(_, _, o)| o);
            let chosen =
                f64::from(tried.map_or(self.opts.opacity, |o| self.opts.with_opacity(o).opacity))
                    / 100.0;
            v.opacity = match (v.style == Style::Card, v.kind == Kind::Idle) {
                _ if self.menu => 1.0,
                (true, true) => (chosen * CARD_IDLE_SHARE).max(IDLE_OPACITY),
                (true, false) => chosen.max(CARD_MIN_OPACITY),
                (false, true) => IDLE_OPACITY,
                (false, false) => chosen,
            };
            v.centred = v.kind == Kind::Move && self.centred;
            // A width dragged in move mode holds for the plain card's working states; messages fit their text.
            let sized = matches!(
                v.kind,
                Kind::Recording | Kind::Transcribing | Kind::Refining | Kind::Move
            );
            if let Some(w) = self
                .opts
                .card_width
                .filter(|_| sized && v.style == Style::Card && v.lines == 0)
            {
                v.w = f64::from(w);
                v.origin.0 = v.w / 2.0;
            }
        }
        v
    }

    /// A take as it looks now, with a sample line when live text is on.
    fn sampled(&self, kind: Kind) -> View {
        let (style, w) = (self.opts.style, self.opts.live_width);
        let live = kind == Kind::Recording && self.opts.live;
        let lines = match (live, style) {
            (false, _) => 0,
            (true, Style::Card) => wrap_lines(SAMPLE_TEXT, f64::from(w)).clamp(1, LIVE_MAX_LINES),
            _ => 1,
        };
        let text = format!("{kind:?}");
        let note = if live { SAMPLE_TEXT } else { "" };
        View {
            still: kind == Kind::Recording,
            ..View::build(style, kind, &text, note, lines, w)
        }
    }

    fn look(&self) -> View {
        let (style, w) = (self.opts.style, self.opts.live_width);
        let card = style == Style::Card;
        let plain = |kind: Kind, text: &str| View::build(style, kind, text, "", 0, w);
        match self.state {
            PipelineState::Recording => {
                // The text is kept even while the live transcript is off: it may still be
                // switched off mid-take, and its "clear" event must not be lost.
                let live = self.opts.live && !self.partial.trim().is_empty();
                let (note, lines) = if live {
                    (&*self.partial, self.lines_seen.max(1))
                } else {
                    ("", 0)
                };
                // The meter styles ignore the line count.
                return View::build(style, Kind::Recording, "Recording", note, lines, w);
            }
            PipelineState::Transcribing => return plain(Kind::Transcribing, "Transcribing"),
            PipelineState::Refining => return plain(Kind::Refining, "Refining"),
            PipelineState::Pasting => return plain(self.busy, &format!("{:?}", self.busy)),
            PipelineState::Idle => {}
        }
        if self.move_mode {
            let (note, lines) = match (card, self.opts.live) {
                (true, true) => ("Drag an edge to change the width.", 2),
                (true, false) => ("", 0),
                _ => ("Drag to move", 1),
            };
            return View::build(style, Kind::Move, "Drag to move", note, lines, w);
        }
        if let Some((kind, ..)) = self.sample {
            return self.sampled(kind);
        }
        if let Some(f) = &self.flash {
            return self.flash_view(f);
        }
        if let Some((_, secs)) = self.waiting {
            let text = format!("Waiting for a text field · {secs} s · Esc cancels");
            let short = format!("Waiting for a text field · {secs} s");
            let f = Flash {
                attention: true,
                ..Flash::message(Kind::Pending, &text, &short, &self.head, Duration::ZERO)
            };
            return self.flash_view(&f);
        }
        if self.opts.show_idle {
            return plain(Kind::Idle, "");
        }
        View::hidden()
    }

    fn flash_view(&self, f: &Flash) -> View {
        let (note, lines) = if self.opts.style == Style::Card {
            (&f.preview, f.lines)
        } else {
            (&f.short, 1)
        };
        let view = View::build(
            self.opts.style,
            f.kind,
            &f.text,
            note,
            lines,
            self.opts.live_width,
        );
        View {
            alert: f.attention && self.opts.alert.cue().bar,
            ..view
        }
    }
}

/// Whole seconds left, rounded up: 14.2 s is "15", the last moment is "1".
fn countdown(left: Duration) -> u64 {
    left.as_millis().div_ceil(1000) as u64
}

/// The first words of a dictation, one short line or two.
fn head_of(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= HEAD_CHARS {
        return flat;
    }
    let cut: String = flat.chars().take(HEAD_CHARS).collect();
    let words = cut.rsplit_once(' ').map_or(cut.as_str(), |(w, _)| w);
    format!("{}…", words.trim_end_matches([' ', '.', ',']))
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

fn cut_at(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end_matches([' ', '.']))
}

/// Short errors are one line ("Microphone: no input device"). Long ones get a
/// title ("Transcription error") and the message on up to two lines, cut with
/// an ellipsis. A tooltip would need the mouse, and the overlay is
/// click-through, so nothing is hidden behind one.
fn error_flash(stage: &str, message: &str) -> Flash {
    // Not an error: the take was pasted. A neutral note, like a dropped take, for as long as an error.
    if message == crate::core::pipeline::LIMIT_NOTE {
        let text = "Time limit reached, take pasted";
        return Flash::line(Kind::Dropped, text, ERROR_FLASH);
    }
    if message == crate::core::pipeline::REPEAT_NOTE {
        let text = "Repeated words cut, part may be missing";
        return Flash::line(Kind::Dropped, text, ERROR_FLASH);
    }
    // Already a sentence with its own call to act: no stage prefix. The error card is clickable (the settings, Setup).
    if message == crate::core::pipeline::ENGINE_MISSING {
        return Flash::line(Kind::Error, message, ERROR_FLASH);
    }
    let mut stage = stage.trim().to_string();
    if let Some(first) = stage.get(..1) {
        stage = first.to_uppercase() + &stage[1..];
    }
    let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let one = if stage.is_empty() {
        flat.clone()
    } else {
        format!("{stage}: {flat}")
    };
    if one.chars().count() <= ERROR_ONE_LINE {
        return Flash::line(Kind::Error, &one, ERROR_FLASH);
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
        short: cut_at(&one, NOTE_CHARS),
        duration: ERROR_FLASH,
        until: None,
        attention: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn opts(style: Style, live: bool) -> Options {
        Options {
            show_idle: false,
            style,
            live,
            live_width: LIVE_DEFAULT,
            opacity: OPACITY_DEFAULT,
            card_width: None,
            alert: Alert::Bar,
        }
    }
    const COMPACT: Options = opts(Style::Card, false);
    const LIVE: Options = opts(Style::Card, true);
    const DOTS: Options = opts(Style::Dot, true);
    const BARS: Options = opts(Style::Bar, true);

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
        m.set_options(Options::new(true, Style::Card, false, LIVE_DEFAULT));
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
        let mut m = Model::new(Options::new(true, Style::Card, false, LIVE_DEFAULT));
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
        assert_eq!(f.short, f.text);
        assert_eq!(error_flash("", "plain").text, "plain");
    }

    /// A take refused for a missing engine: the sentence as it is (no "Engine:" in front), and the card takes the
    /// click that opens the settings.
    #[test]
    fn a_refused_take_shows_the_one_line_that_opens_setup() {
        let t0 = Instant::now();
        let mut m = Model::new(COMPACT);
        let missing = Event::Error {
            stage: "engine".into(),
            message: crate::core::pipeline::ENGINE_MISSING.into(),
        };
        state(&mut m, PipelineState::Recording, t0);
        m.on_event(&missing, t0);
        state(&mut m, PipelineState::Idle, t0);
        let v = m.view();
        assert_eq!(v.kind, Kind::Error);
        assert_eq!(v.text, "Speech engine missing. Click to set up.");
        assert!(v.interactive, "a click on it opens the settings");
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
        assert!(v.interactive, "a click opens the settings");
    }

    #[test]
    fn very_long_error_is_cut_with_an_ellipsis() {
        let f = error_flash("engine", &"word ".repeat(100));
        assert_eq!(f.preview.chars().count(), ERROR_DETAIL_CHARS);
        assert!(f.preview.ends_with('…'));
        assert_eq!(f.lines, 2, "never more than two lines");
        assert!(
            f.short.chars().count() <= NOTE_CHARS && f.short.ends_with('…'),
            "one line for the meters"
        );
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
        assert!(!m.move_mode);
        assert_eq!(m.view(), View::hidden());
    }

    #[test]
    fn live_move_mode_is_a_card_with_the_saved_width() {
        let mut m = Model::new(Options::new(false, Style::Card, true, 500));
        m.set_move_mode(true);
        let v = m.view();
        assert_eq!(v.kind, Kind::Move);
        assert_eq!(v.size(), (500.0, 72.0));
        assert!(v.interactive);
    }

    #[test]
    fn sizes_fit_the_text_and_stay_in_bounds() {
        let t0 = Instant::now();
        let mut m = Model::new(Options::new(true, Style::Card, false, LIVE_DEFAULT));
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

    // ---- card with the live transcript

    #[test]
    fn card_ignores_partial_text_while_the_live_transcript_is_off() {
        let t0 = Instant::now();
        let mut m = Model::new(COMPACT);
        state(&mut m, PipelineState::Recording, t0);
        partial(&mut m, "hello there", t0);
        let v = m.view();
        assert_eq!((v.lines, v.preview.as_str()), (0, ""));
        assert_eq!(v.size().1, 32.0);
    }

    #[test]
    fn live_text_goes_away_with_the_module_and_with_an_empty_partial() {
        let t0 = Instant::now();
        for style in [Style::Card, Style::Dot] {
            let mut m = Model::new(opts(style, true));
            state(&mut m, PipelineState::Recording, t0);
            partial(&mut m, "some words", t0);
            assert_eq!(m.view().lines, 1);
            partial(&mut m, "", t0);
            assert_eq!(m.view().lines, 0, "the module's clear event");
            partial(&mut m, "more words", t0);
            m.set_options(opts(style, false));
            assert_eq!(m.view().lines, 0, "switched off mid-take");
            m.set_options(opts(style, true));
            assert_eq!(m.view().preview, "more words");
        }
    }

    #[test]
    fn live_card_without_text_is_the_plain_pill() {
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
    fn live_card_grows_in_lines_and_never_shrinks() {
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
    fn live_card_stops_at_three_lines_and_keeps_the_end() {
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
        assert_eq!(
            Options::new(false, Style::Card, true, 10).live_width,
            LIVE_MIN
        );
        assert_eq!(
            Options::new(false, Style::Card, true, 5000).live_width,
            LIVE_MAX
        );
        let mut m = Model::new(Options::new(false, Style::Card, true, 480));
        state(&mut m, PipelineState::Recording, t0);
        partial(&mut m, "hi", t0);
        assert_eq!(m.view().size().0, 480.0);
        // narrower window wraps earlier
        let mut n = Model::new(Options::new(false, Style::Card, true, LIVE_MIN));
        state(&mut n, PipelineState::Recording, t0);
        let text = "one two three four five six seven eight nine ten eleven twelve";
        partial(&mut m, text, t0);
        partial(&mut n, text, t0);
        assert!(n.view().lines > m.view().lines);
    }

    // ---- dot and bar

    /// Both meter styles with the same expectations.
    fn meters() -> [(Style, Options); 2] {
        [(Style::Dot, DOTS), (Style::Bar, BARS)]
    }

    #[test]
    fn meter_idle_minimum_is_ten_to_twenty_pixels() {
        for (style, o) in meters() {
            let mut m = Model::new(Options {
                show_idle: true,
                ..o
            });
            let v = m.view();
            assert_eq!((v.kind, v.style), (Kind::Idle, style));
            assert!((10.0..=20.0).contains(&v.min), "{style:?} min {}", v.min);
            assert!(v.max > v.min * 2.0, "{style:?} has room to grow");
            assert!(!v.interactive, "the transparent box never swallows clicks");
            assert_eq!(m.deadline(), None);
            m.set_options(Options {
                show_idle: false,
                ..o
            });
            assert_eq!(m.view(), View::hidden(), "off: nothing on screen");
        }
    }

    #[test]
    fn meter_box_holds_the_largest_meter_and_the_pulse() {
        // rings reach 1.2 times their size: dot 56 px, bar 132 x 30 px (overlay.css)
        let d = View::build(Style::Dot, Kind::Refining, "", "", 0, LIVE_DEFAULT);
        assert_eq!(d.size(), (136.0, 158.0));
        assert!(d.max <= d.w && 56.0 * 1.2 <= d.w);
        // the dot grows around its centre (the anchor), and the rings sit around the same point
        assert!(DOT.rest_y + 56.0 * 1.14 / 2.0 <= d.h, "rings fit below");
        assert_eq!(
            DOT.rest_y,
            DOT.max / 2.0,
            "the largest dot touches the top of the box"
        );
        assert_eq!(DOT.rest_y, DOT.bottom - DOT.max / 2.0);
        let b = View::build(Style::Bar, Kind::Refining, "", "", 0, LIVE_DEFAULT);
        assert_eq!(b.size(), (708.0, 40.0));
        assert!(b.max <= b.w && 132.0 * 1.2 <= b.w && 30.0 * 1.2 <= b.h);
        assert!(
            !b.interactive,
            "the wide transparent box never takes a click"
        );
    }

    #[test]
    fn meter_follows_the_pipeline_with_one_fixed_window() {
        let t0 = Instant::now();
        for (style, o) in meters() {
            let mut m = Model::new(o);
            state(&mut m, PipelineState::Recording, t0);
            let rec = m.view();
            assert_eq!((rec.kind, rec.style), (Kind::Recording, style));
            assert!(!rec.interactive);
            state(&mut m, PipelineState::Transcribing, t0);
            assert_eq!(m.view().kind, Kind::Transcribing);
            state(&mut m, PipelineState::Refining, t0);
            let pulse = m.view();
            assert_eq!(pulse.kind, Kind::Refining, "the pulse is on");
            assert_eq!(pulse.size(), rec.size(), "no window change between states");
            assert_eq!(pulse.lines, 0, "the pulse has no text");
            state(&mut m, PipelineState::Pasting, t0);
            assert_eq!(m.view().kind, Kind::Refining, "pasting keeps the look");
            state(&mut m, PipelineState::Idle, t0);
            assert_eq!(m.view(), View::hidden(), "the pulse is off");
        }
    }

    #[test]
    fn the_grey_line_sits_under_the_fixed_bottom_edge() {
        // overlay.css: --bot = h - bottom, --ny = bottom + 6 (dot 30 / 134, bar 13.5 / 32.5).
        // The meter never reaches below `bottom`, so the line never moves with the level.
        for m in [&DOT, &BAR] {
            let v = View::meter(m, Style::Dot, Kind::Recording, "", "text", LIVE_MIN);
            assert!(
                m.bottom + NOTE_GAP + NOTE_LINE <= v.h,
                "line inside the window"
            );
        }
        assert_eq!(
            BAR.bottom,
            BAR.h / 2.0 + 13.0 / 2.0,
            "the bar is centred in its box"
        );
        assert_eq!(DOT.h - DOT.bottom, 30.0);
    }

    #[test]
    fn meter_is_centred_on_its_anchor_with_and_without_text() {
        let t0 = Instant::now();
        for (_, o) in meters() {
            let mut m = Model::new(o);
            state(&mut m, PipelineState::Recording, t0);
            let plain = m.view();
            assert_eq!(plain.origin.0, plain.w / 2.0);
            partial(&mut m, "hello world", t0);
            let text = m.view();
            assert_eq!((text.preview.as_str(), text.lines), ("hello world", 1));
            assert_eq!(
                text.w,
                plain.w.max(f64::from(LIVE_DEFAULT)),
                "as wide as the live width"
            );
            assert!(text.h >= plain.h);
            // the width is the setting: a wider line widens the window, the meter stays centred
            let wide = View::meter(
                if o.style == Style::Dot { &DOT } else { &BAR },
                o.style,
                Kind::Recording,
                "",
                "hello",
                LIVE_MAX,
            );
            assert!(wide.w >= f64::from(LIVE_MAX) && wide.origin.0 == wide.w / 2.0);
            // the meter itself does not move when the line appears
            assert_eq!(text.origin.1, plain.origin.1);
            assert_eq!(text.origin.0, text.w / 2.0);
        }
    }

    #[test]
    fn meter_shows_only_the_end_of_a_long_live_text() {
        let t0 = Instant::now();
        let mut m = Model::new(DOTS);
        state(&mut m, PipelineState::Recording, t0);
        let words: Vec<String> = (0..80).map(|i| format!("word{i}")).collect();
        partial(&mut m, &words.join(" "), t0);
        let v = m.view();
        assert!(v.preview.chars().count() <= PREVIEW_KEEP_CHARS);
        assert!(v.preview.ends_with("word79"));
        assert_eq!(v.lines, 1, "one line, never a card");
        // without the live transcript module there is no line
        let mut off = Model::new(opts(Style::Dot, false));
        state(&mut off, PipelineState::Recording, t0);
        partial(&mut off, "hello", t0);
        assert_eq!(off.view().lines, 0);
        // the line belongs to the take
        state(&mut m, PipelineState::Transcribing, t0);
        assert_eq!(m.view().lines, 0);
    }

    #[test]
    fn meter_shows_dropped_and_error_as_a_short_grey_line() {
        let t0 = Instant::now();
        for (_, o) in meters() {
            let mut m = Model::new(o);
            m.on_event(
                &Event::Dropped {
                    reason: "cancelled".into(),
                },
                t0,
            );
            let v = m.view();
            assert_eq!(
                (v.kind, v.preview.as_str(), v.lines),
                (Kind::Dropped, "Cancelled", 1)
            );
            assert!(!v.interactive);
            assert_eq!(m.deadline(), Some(t0 + DROPPED_FLASH), "short");
            m.tick(t0 + DROPPED_FLASH);
            assert_eq!(m.view(), View::hidden());

            m.on_event(
                &Event::Error {
                    stage: "transcription".into(),
                    message: "The speech engine is missing. Set the engine folder in the settings."
                        .into(),
                },
                t0,
            );
            let e = m.view();
            assert_eq!(e.kind, Kind::Error);
            assert_eq!(e.lines, 1);
            assert!(e.preview.starts_with("Transcription: The speech engine"));
            assert!(e.preview.chars().count() <= NOTE_CHARS);
            assert!(e.preview.ends_with('…'));
            assert_eq!(m.deadline(), Some(t0 + ERROR_FLASH));
            // and a take wipes it
            state(&mut m, PipelineState::Recording, t0);
            state(&mut m, PipelineState::Idle, t0);
            assert_eq!(m.view(), View::hidden());
        }
    }

    #[test]
    fn meter_move_mode_is_the_only_draggable_state() {
        for (_, o) in meters() {
            let mut m = Model::new(Options {
                show_idle: true,
                ..o
            });
            assert!(!m.view().interactive, "idle marker is click-through");
            m.set_move_mode(true);
            let v = m.view();
            assert_eq!(v.kind, Kind::Move);
            assert!(v.preview.starts_with("Drag to move"));
            assert!(v.interactive);
            assert!(v.w >= 320.0, "room for the hint and the Done button");
        }
    }

    #[test]
    fn anchor_point_is_the_same_across_styles_and_kinds() {
        // The middle of the card, the dot and the bar all sit on the anchor.
        let card = View::simple(Kind::Recording, "Recording");
        assert_eq!(card.origin, (card.w / 2.0, 16.0));
        let idle = View::simple(Kind::Idle, "");
        assert_eq!(idle.origin, (idle.w / 2.0, 16.0));
        let live = View::card(Kind::Recording, "Recording", "text", 2, 360);
        assert_eq!(live.origin.0, 180.0, "the card grows to both sides");
        // the dot: its centre at every size, the middle of the 128 px region it grows in
        assert_eq!(
            View::build(Style::Dot, Kind::Recording, "", "", 0, 360).origin,
            (68.0, 64.0)
        );
        assert_eq!(
            View::build(Style::Bar, Kind::Idle, "", "", 0, 360).origin,
            (354.0, 20.0)
        );
    }

    #[test]
    fn the_card_keeps_its_text_readable() {
        let t0 = Instant::now();
        let o = Options::new(true, Style::Card, false, LIVE_DEFAULT).with_opacity(OPACITY_MIN);
        let mut m = Model::new(o);
        assert!(
            (m.view().opacity - 0.2).abs() < 1e-9,
            "idle card at its floor"
        );
        for (slider, idle) in [(30, 0.2), (60, 0.33), (90, 0.495), (100, 0.55)] {
            m.set_options(o.with_opacity(slider));
            assert!(
                (m.view().opacity - idle).abs() < 1e-9,
                "idle follows {slider}"
            );
        }
        m.set_menu(true);
        assert_eq!(m.view().opacity, 1.0, "menu open: full");
        m.set_menu(false);
        assert!((m.view().opacity - 0.55).abs() < 1e-9, "menu closed: back");
        m.set_options(o);
        state(&mut m, PipelineState::Recording, t0);
        assert!(
            (m.view().opacity - 0.6).abs() < 1e-9,
            "the slider's 20 % lifts to 60 %"
        );
        m.set_options(o.with_opacity(80));
        assert!(
            (m.view().opacity - 0.8).abs() < 1e-9,
            "above the floor the slider rules"
        );
        let mut dot = Model::new(
            Options::new(true, Style::Dot, false, LIVE_DEFAULT).with_opacity(OPACITY_MIN),
        );
        state(&mut dot, PipelineState::Recording, t0);
        assert!(
            (dot.view().opacity - 0.2).abs() < 1e-9,
            "meters have no floor"
        );
    }

    #[test]
    fn a_dragged_card_width_holds_for_the_working_states() {
        let t0 = Instant::now();
        let mut m = Model::new(COMPACT.with_card_width(Some(300)));
        m.set_move_mode(true);
        assert_eq!(m.view().w, 300.0);
        m.set_move_mode(false);
        for s in [
            PipelineState::Recording,
            PipelineState::Transcribing,
            PipelineState::Refining,
        ] {
            state(&mut m, s, t0);
            let v = m.view();
            assert_eq!((v.w, v.origin.0), (300.0, 150.0), "{s:?}");
        }
        state(&mut m, PipelineState::Idle, t0);
        m.on_event(
            &Event::Dropped {
                reason: "too_short".into(),
            },
            t0,
        );
        assert!(m.view().w < 300.0, "a message fits its text");
        for (asked, got) in [(10, CARD_MIN), (9000, CARD_MAX), (250, 250)] {
            assert_eq!(COMPACT.with_card_width(Some(asked)).card_width, Some(got));
        }
        // the live card keeps its own width
        let mut l = Model::new(LIVE.with_card_width(Some(200)));
        state(&mut l, PipelineState::Recording, t0);
        partial(&mut l, "hello there", t0);
        assert_eq!(l.view().w, f64::from(LIVE_DEFAULT));
    }

    #[test]
    fn the_time_limit_note_is_no_error() {
        let t0 = Instant::now();
        let mut m = Model::new(DOTS);
        let note = Event::Error {
            stage: "recording".into(),
            message: crate::core::pipeline::LIMIT_NOTE.into(),
        };
        m.on_event(&note, t0);
        let v = m.view();
        assert_eq!(v.kind, Kind::Dropped, "neutral, not the error colour");
        assert_eq!(v.preview, "Time limit reached, take pasted");
        assert_eq!(m.deadline(), Some(t0 + ERROR_FLASH));
        let mut c = Model::new(COMPACT);
        c.on_event(&note, t0);
        assert_eq!(
            (c.view().kind, c.view().text.as_str()),
            (Kind::Dropped, "Time limit reached, take pasted")
        );
        c.on_event(
            &Event::Error {
                stage: "recording".into(),
                message: "Microphone lost".into(),
            },
            t0,
        );
        assert_eq!(
            c.view().kind,
            Kind::Error,
            "other recording errors stay errors"
        );
    }

    #[test]
    fn the_repeated_words_note_is_no_error() {
        let t0 = Instant::now();
        let note = Event::Error {
            stage: "transcription".into(),
            message: crate::core::pipeline::REPEAT_NOTE.into(),
        };
        for style in [DOTS, COMPACT] {
            let mut m = Model::new(style);
            m.on_event(&note, t0);
            let v = m.view();
            assert_eq!(v.kind, Kind::Dropped, "neutral, not the error colour");
            assert_eq!(v.text, "Repeated words cut, part may be missing");
            assert!(
                v.text.chars().count() <= NOTE_CHARS,
                "one line for the meters"
            );
            assert_eq!(m.deadline(), Some(t0 + ERROR_FLASH));
        }
        // Held back until the take is over, like every flash.
        let mut m = Model::new(COMPACT);
        state(&mut m, PipelineState::Pasting, t0);
        m.on_event(&note, t0);
        assert_eq!(m.deadline(), None);
        state(&mut m, PipelineState::Idle, t0);
        assert_eq!(m.deadline(), Some(t0 + ERROR_FLASH));
        // Other transcription errors stay errors.
        m.on_event(
            &Event::Error {
                stage: "transcription".into(),
                message: "The engine stopped".into(),
            },
            t0,
        );
        assert_eq!(m.view().kind, Kind::Error);
    }

    /// The bar flash (`View::alert`) is on for what needs the user, and only under the "bar" alert style.
    #[test]
    fn the_bar_flash_follows_the_alert_style_and_the_event() {
        let t0 = Instant::now();
        let err = |stage: &str, message: &str| Event::Error {
            stage: stage.into(),
            message: message.into(),
        };
        let held = Event::PasteHeld {
            hotkey: "Ctrl+V".into(),
        };
        let wait = Event::PendingPaste {
            until_ms: crate::core::unix_ms() + 10_000,
        };
        let repeat = err("transcription", crate::core::pipeline::REPEAT_NOTE);
        let limit = err("recording", crate::core::pipeline::LIMIT_NOTE);
        let dropped = Event::Dropped {
            reason: "too_short".into(),
        };
        let cases = [
            (&held, true),
            (&wait, true),
            (&repeat, true),
            (&err("paste", "No window"), true),
            (&err("engine", crate::core::pipeline::ENGINE_MISSING), true),
            (&limit, false),
            (&err("hotkey", "Taken"), false),
            (&dropped, false),
        ];
        for style in [
            Alert::Bar,
            Alert::Off,
            Alert::Sound,
            Alert::Screen,
            Alert::ScreenSound,
        ] {
            for (event, needs) in cases {
                let mut m = Model::new(COMPACT.with_alert(style));
                m.on_event(event, t0);
                assert!(m.view().visible(), "{event:?} shows");
                assert_eq!(
                    m.view().alert,
                    needs && style == Alert::Bar,
                    "{event:?} under {style:?}"
                );
            }
        }
        // A held paste while one already waits is no new call (the countdown shows it).
        let mut m = Model::new(COMPACT);
        m.on_event(&wait, t0);
        m.on_event(&held, t0);
        assert!(m.view().alert, "the countdown flashes");
        assert_eq!(m.view().kind, Kind::Pending);
        // Messages that are no call stay quiet in every style.
        let mut m = Model::new(DOTS);
        m.on_event(&dropped, t0);
        assert!(!m.view().alert);
    }

    #[test]
    fn a_dropped_card_snaps_by_its_middle() {
        use super::super::place::{self, Mon, Rect};
        let r = Rect {
            x: 0,
            y: 0,
            w: 2560,
            h: 1392,
        };
        let mon = Mon {
            name: "A".into(),
            bounds: Rect { h: 1440, ..r },
            work: r,
            scale: 1.0,
            primary: true,
        };
        for v in [
            View::simple(Kind::Idle, ""),
            View::card(Kind::Recording, "Recording", "text", 2, 360),
        ] {
            // dropped 20 px right of the middle: inside the 2 % zone
            let x = 1280 - (v.w / 2.0) as i32 + 20;
            let a = place::to_anchor(x, 1000, v.origin, std::slice::from_ref(&mon)).unwrap();
            let (a, snapped) = place::snap_centre(a, SNAP_PCT);
            assert!(snapped);
            let t = place::target(
                Some(a),
                v.origin,
                v.size(),
                None,
                None,
                std::slice::from_ref(&mon),
            )
            .unwrap();
            assert_eq!(
                f64::from(t.x) + v.w / 2.0,
                1280.0,
                "the middle of the card is the middle of the screen"
            );
        }
    }

    #[test]
    fn meters_follow_the_slider_and_idle_is_fixed() {
        let t0 = Instant::now();
        for style in [Style::Dot, Style::Bar] {
            let o = Options::new(true, style, false, LIVE_DEFAULT);
            let mut m = Model::new(o);
            assert_eq!(m.view().kind, Kind::Idle);
            assert!((m.view().opacity - 0.2).abs() < 1e-9, "fixed");
            state(&mut m, PipelineState::Recording, t0);
            assert!(
                (m.view().opacity - 0.9).abs() < 1e-9,
                "the default is clearly visible"
            );
            m.set_options(o.with_opacity(50));
            assert!((m.view().opacity - 0.5).abs() < 1e-9);
            state(&mut m, PipelineState::Idle, t0);
            assert!(
                (m.view().opacity - 0.2).abs() < 1e-9,
                "the slider does not reach idle"
            );
            m.set_options(o.with_opacity(0));
            assert!((m.view().opacity - 0.2).abs() < 1e-9);
            state(&mut m, PipelineState::Recording, t0);
            assert!((m.view().opacity - 0.2).abs() < 1e-9, "20 % at least");
            assert_eq!(o.with_opacity(250).opacity, 100);
        }
        assert_eq!(
            Model::new(COMPACT).view(),
            View::hidden(),
            "hidden is hidden"
        );
    }

    #[test]
    fn centred_shows_only_in_move_mode() {
        let mut m = Model::new(Options::new(true, Style::Bar, false, LIVE_DEFAULT));
        m.set_centred(true);
        assert!(!m.view().centred, "idle shows no guide");
        m.set_move_mode(true);
        assert!(!m.view().centred, "a new move starts off centre");
        m.set_centred(true);
        assert!(m.view().centred);
        m.set_move_mode(false);
        assert!(!m.view().centred);
    }

    #[test]
    fn style_names_in_settings() {
        for (s, name) in [
            (Style::Card, "card"),
            (Style::Dot, "dot"),
            (Style::Bar, "bar"),
        ] {
            assert_eq!(serde_json::to_value(s).unwrap(), name);
            assert_eq!(serde_json::from_value::<Style>(name.into()).unwrap(), s);
        }
        assert!(serde_json::from_value::<Style>("hal".into()).is_err());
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
        assert_eq!(v["style"], "card");
        assert_eq!(v["text"], "Recording");
        assert_eq!(v["interactive"], false);
        assert_eq!(v["lines"], 0);
        assert_eq!(v["preview"], "");
        let d = serde_json::to_value(View::build(Style::Dot, Kind::Idle, "", "", 0, 360)).unwrap();
        assert_eq!(
            (d["min"].as_f64(), d["max"].as_f64()),
            (Some(16.0), Some(128.0))
        );
        assert!(d.get("origin").is_none());
    }

    #[test]
    fn a_sample_looks_like_a_take_not_like_move_mode_and_ends_by_itself() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        for o in [COMPACT, DOTS, BARS] {
            let mut m = Model::new(o.with_opacity(30));
            m.preview(Kind::Recording, None, t0);
            let v = m.view();
            assert_eq!(v.kind, Kind::Recording, "the look of a take");
            assert!(!v.interactive && v.still, "no frame, no drag");
            let want = if o.style == Style::Card { 0.6 } else { 0.3 };
            assert!((v.opacity - want).abs() < 1e-9, "at the chosen opacity");
            assert_eq!(m.deadline(), Some(t0 + SAMPLE_FOR));
            // Every change moves the end; nothing before it.
            m.preview(Kind::Recording, None, t0 + ms(600));
            m.tick(t0 + ms(1500));
            assert_eq!(m.view().kind, Kind::Recording);
            assert_eq!(m.deadline(), Some(t0 + ms(1600)));
            m.tick(t0 + ms(1600));
            assert_eq!(m.view(), View::hidden());
            assert_eq!(m.deadline(), None, "no timer once it is over");
        }
    }

    #[test]
    fn a_tried_opacity_goes_with_its_sample() {
        // The slider moves, the page never saves: the next sample is at the stored opacity again.
        let t0 = Instant::now();
        let mut m = Model::new(DOTS.with_opacity(90));
        m.preview(Kind::Recording, Some(40), t0);
        assert!((m.view().opacity - 0.4).abs() < 1e-9, "the tried value");
        m.preview(Kind::Recording, Some(5), t0);
        assert!((m.view().opacity - 0.2).abs() < 1e-9, "never invisible");
        m.tick(t0 + SAMPLE_FOR);
        m.preview(Kind::Recording, None, t0 + SAMPLE_FOR);
        assert!((m.view().opacity - 0.9).abs() < 1e-9, "the stored value");
    }

    #[test]
    fn samples_show_live_text_and_pulse_and_who_wins() {
        let t0 = Instant::now();
        for o in [LIVE, DOTS, BARS] {
            let mut m = Model::new(o);
            m.preview(Kind::Recording, None, t0);
            let v = m.view();
            assert_eq!((v.kind, v.preview.as_str()), (Kind::Recording, SAMPLE_TEXT));
            assert!(v.lines >= 1 && !v.interactive);
            m.preview(Kind::Refining, None, t0);
            assert_eq!(m.view().kind, Kind::Refining);
            assert!(m.view().preview.is_empty());
            // Move mode and a real take win; a sample asked for during a take is ignored.
            m.set_move_mode(true);
            assert_eq!(m.view().kind, Kind::Move);
            m.set_move_mode(false);
            assert_eq!(m.view(), View::hidden(), "move mode ended the sample");
            state(&mut m, PipelineState::Recording, t0);
            m.preview(Kind::Recording, None, t0);
            state(&mut m, PipelineState::Idle, t0);
            assert_eq!(m.view(), View::hidden());
        }
        let mut m = Model::new(COMPACT);
        m.preview(Kind::Recording, None, t0);
        assert!(m.view().preview.is_empty(), "no live text, no sample line");
    }

    const WORDS: &str = "Please send the report to Anna before the meeting on Monday and add the numbers from the second quarter to it.";

    fn text_ready(m: &mut Model, now: Instant) {
        m.on_event(
            &Event::TextReady {
                text: WORDS.into(),
                duration_ms: 2000,
            },
            now,
        );
    }

    /// Stage 1: the card says what happened and shows the first words; a meter has one grey line; both end alone.
    #[test]
    fn a_held_paste_says_so_with_the_first_words_and_ends_by_itself() {
        let t0 = Instant::now();
        let held = Event::PasteHeld {
            hotkey: "Ctrl+Alt+V".into(),
        };
        let mut m = Model::new(COMPACT);
        text_ready(&mut m, t0);
        m.on_event(&held, t0);
        let v = m.view();
        assert_eq!(
            (v.kind, v.text.as_str()),
            (Kind::Held, "No text field · Ctrl+Alt+V pastes it")
        );
        assert!(
            v.preview.starts_with("Please send the report") && v.preview.ends_with('…'),
            "{}",
            v.preview
        );
        assert!(v.lines >= 1 && !v.interactive);
        assert_eq!(m.deadline(), Some(t0 + HELD_FLASH));
        m.tick(t0 + HELD_FLASH);
        assert_eq!(m.view(), View::hidden());
        for style in [DOTS, BARS] {
            let mut m = Model::new(style);
            text_ready(&mut m, t0);
            m.on_event(&held, t0);
            let v = m.view();
            assert_eq!((v.kind, v.lines), (Kind::Held, 1));
            assert_eq!(v.preview, "No text field · Ctrl+Alt+V pastes it");
        }
    }

    /// Stage 2: a countdown while a text waits (the one timer, once a second), the end in each way.
    #[test]
    fn a_waiting_text_counts_down_and_each_end_is_told() {
        let t0 = Instant::now();
        let waits = Event::PendingPaste {
            until_ms: crate::core::unix_ms() + 14_000,
        };
        let ended = |reason: &str, window: Option<&str>| Event::PendingEnded {
            reason: reason.into(),
            window: window.map(str::to_string),
        };
        let mut m = Model::new(LIVE);
        text_ready(&mut m, t0);
        m.on_event(
            &Event::PasteHeld {
                hotkey: "Ctrl+Alt+V".into(),
            },
            t0,
        );
        m.on_event(&waits, t0);
        let v = m.view();
        assert_eq!(
            (v.kind, v.text.as_str()),
            (
                Kind::Pending,
                "Waiting for a text field · 14 s · Esc cancels"
            )
        );
        assert!(
            v.preview.starts_with("Please send"),
            "the first words stay under it"
        );
        // Held and the countdown at once (the other order of the two events): the countdown stays.
        m.on_event(
            &Event::PasteHeld {
                hotkey: "Ctrl+Alt+V".into(),
            },
            t0,
        );
        assert_eq!(m.view().kind, Kind::Pending);
        // One tick a second, and only while waiting.
        let next = m.deadline().unwrap();
        assert!(
            next > t0 && next <= t0 + Duration::from_secs(1),
            "{:?}",
            next - t0
        );
        m.tick(t0 + Duration::from_millis(1500));
        assert_eq!(
            m.view().text,
            "Waiting for a text field · 13 s · Esc cancels"
        );
        // Pasted: where, and the first words, for a few seconds.
        m.on_event(
            &ended("pasted", Some("Untitled - Notepad")),
            t0 + Duration::from_secs(2),
        );
        let v = m.view();
        assert_eq!(
            (v.kind, v.text.as_str()),
            (Kind::Pasted, "Pasted into Untitled - Notepad")
        );
        assert!(v.preview.starts_with("Please send"));
        assert_eq!(
            m.deadline(),
            Some(t0 + Duration::from_secs(2) + PASTED_FLASH)
        );
        // The other ends.
        for (reason, shown) in [
            ("timeout", Some("Not pasted: timed out")),
            ("cancelled", Some("Cancelled")),
            ("replaced", None),
        ] {
            let mut m = Model::new(COMPACT);
            m.on_event(&waits, t0);
            m.on_event(&ended(reason, None), t0);
            match shown {
                Some(text) => assert_eq!(m.view().text, text),
                None => assert_eq!(
                    m.view(),
                    View::hidden(),
                    "a new dictation replaced it: nothing to say"
                ),
            }
        }
        // A meter has the short line.
        let mut m = Model::new(BARS);
        m.on_event(&waits, t0);
        assert_eq!(m.view().preview, "Waiting for a text field · 14 s");
        // No timer without a waiting text.
        let mut m = Model::new(COMPACT);
        m.on_event(&waits, t0);
        m.on_event(&ended("pasted", None), t0);
        m.tick(t0 + PASTED_FLASH);
        assert_eq!(m.deadline(), None);
    }

    #[test]
    fn the_first_words_are_cut_at_a_word() {
        assert_eq!(
            head_of(
                "  short   text 
 here"
            ),
            "short text here"
        );
        let long = "word ".repeat(30);
        let h = head_of(&long);
        assert!(
            h.chars().count() <= HEAD_CHARS + 1 && h.ends_with("word…"),
            "{h}"
        );
    }
}
