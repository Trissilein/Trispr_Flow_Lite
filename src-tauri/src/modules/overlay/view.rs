//! What the overlay shows. Pure: events in, one `View` out, no window, no clock
//! of its own (the caller passes `now`), so every rule is tested without a desktop.
//!
//! Priority: busy pipeline state, then move mode, then a short flash (dropped
//! take or error), then the idle dot (only when "show when idle" is on), then
//! nothing. Flashes wait for the pipeline to be idle: the pipeline publishes
//! `Dropped` and `Error` while still in the old state.

use crate::core::events::Event;
use crate::core::pipeline::PipelineState;
use serde::Serialize;
use std::time::{Duration, Instant};

pub const DROPPED_FLASH: Duration = Duration::from_millis(1500);
pub const ERROR_FLASH: Duration = Duration::from_millis(4000);
const ERROR_CHARS: usize = 48;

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
    /// Takes mouse input (drag). Everything else is click-through.
    pub interactive: bool,
}

impl View {
    fn new(kind: Kind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            interactive: matches!(kind, Kind::Idle | Kind::Move),
        }
    }

    pub fn hidden() -> Self {
        Self::new(Kind::Hidden, "")
    }

    pub fn visible(&self) -> bool {
        self.kind != Kind::Hidden
    }

    /// Window size in logical pixels. The pill fills the window, so there is
    /// no transparent margin that would swallow clicks.
    pub fn size(&self) -> (f64, f64) {
        const H: f64 = 32.0;
        // Padding, border, dot and gaps. Segoe UI at 12 px measures about 5.3 px per
        // character; 5.6 leaves room for wider fonts. Measured 2026-11-21.
        const FIXED: f64 = 44.0;
        const CHAR: f64 = 5.6;
        const GRIP: f64 = 14.0;
        match self.kind {
            Kind::Hidden | Kind::Idle => (52.0, H),
            // + gap and the 48 px meter
            Kind::Recording => (FIXED + text_px(&self.text, CHAR) + 56.0, H),
            // + gap and the Done button
            Kind::Move => (FIXED + GRIP + text_px(&self.text, CHAR) + 60.0, H),
            _ => ((FIXED + text_px(&self.text, CHAR)).clamp(96.0, 440.0), H),
        }
    }
}

fn text_px(text: &str, per_char: f64) -> f64 {
    (text.chars().count() as f64 * per_char).ceil()
}

#[derive(Clone, Debug)]
struct Flash {
    kind: Kind,
    text: String,
    duration: Duration,
    /// Set when the flash first becomes visible.
    until: Option<Instant>,
}

pub struct Model {
    state: PipelineState,
    /// Last busy look, kept while the state is `Pasting`.
    busy: Kind,
    show_idle: bool,
    move_mode: bool,
    flash: Option<Flash>,
}

impl Model {
    pub fn new(show_idle: bool) -> Self {
        Self {
            state: PipelineState::Idle,
            busy: Kind::Transcribing,
            show_idle,
            move_mode: false,
            flash: None,
        }
    }

    pub fn set_show_idle(&mut self, on: bool) {
        self.show_idle = on;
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
            Event::Dropped { reason } => {
                self.flash = Some(Flash {
                    kind: Kind::Dropped,
                    text: dropped_text(reason).into(),
                    duration: DROPPED_FLASH,
                    until: None,
                });
            }
            Event::Error { stage, message } => {
                self.flash = Some(Flash {
                    kind: Kind::Error,
                    text: error_text(stage, message),
                    duration: ERROR_FLASH,
                    until: None,
                });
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
        match self.state {
            PipelineState::Recording => return View::new(Kind::Recording, "Recording"),
            PipelineState::Transcribing => return busy_view(Kind::Transcribing),
            PipelineState::Refining => return busy_view(Kind::Refining),
            PipelineState::Pasting => return busy_view(self.busy),
            PipelineState::Idle => {}
        }
        if self.move_mode {
            return View::new(Kind::Move, "Drag to move");
        }
        if let Some(f) = &self.flash {
            return View::new(f.kind, f.text.clone());
        }
        if self.show_idle {
            return View::new(Kind::Idle, "");
        }
        View::hidden()
    }
}

fn busy_view(kind: Kind) -> View {
    View::new(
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
        "empty" => "Nothing heard",
        "silence" => "No speech",
        "hallucination" => "Ignored",
        _ => "Nothing pasted",
    }
}

/// "microphone" + "no input device" -> "Microphone: no input device", one line, cut at 48 characters.
fn error_text(stage: &str, message: &str) -> String {
    let mut stage = stage.trim().to_string();
    if let Some(first) = stage.get(..1) {
        stage = first.to_uppercase() + &stage[1..];
    }
    let flat: String = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let full = if stage.is_empty() {
        flat
    } else {
        format!("{stage}: {flat}")
    };
    if full.chars().count() <= ERROR_CHARS {
        return full;
    }
    let cut: String = full.chars().take(ERROR_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(m: &mut Model, s: PipelineState, now: Instant) {
        m.on_event(&Event::StateChanged { state: s }, now);
    }

    #[test]
    fn idle_is_hidden_unless_asked() {
        let mut m = Model::new(false);
        assert_eq!(m.view(), View::hidden());
        assert!(!m.view().visible());
        m.set_show_idle(true);
        assert_eq!(m.view().kind, Kind::Idle);
        assert!(m.view().interactive);
        assert_eq!(m.deadline(), None, "idle needs no timer");
    }

    #[test]
    fn follows_the_pipeline() {
        let now = Instant::now();
        let mut m = Model::new(false);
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
        let mut m = Model::new(false);
        state(&mut m, PipelineState::Transcribing, now);
        state(&mut m, PipelineState::Pasting, now);
        assert_eq!(m.view().kind, Kind::Transcribing);
    }

    #[test]
    fn dropped_flash_waits_for_idle_then_expires() {
        let t0 = Instant::now();
        let mut m = Model::new(false);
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
    fn flash_falls_back_to_idle_dot() {
        let t0 = Instant::now();
        let mut m = Model::new(true);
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
        let mut m = Model::new(false);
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
    fn error_text_is_one_short_line() {
        assert_eq!(
            error_text("microphone", "no input\n device  found"),
            "Microphone: no input device found"
        );
        let long = error_text("transcription", &"x".repeat(200));
        assert_eq!(long.chars().count(), ERROR_CHARS);
        assert!(long.ends_with('…'));
        assert_eq!(error_text("", "plain"), "plain");
    }

    #[test]
    fn dropped_reasons_have_words() {
        for (r, t) in [
            ("too_short", "Too short"),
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
        let mut m = Model::new(false);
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
    fn sizes_fit_the_text_and_stay_in_bounds() {
        let t0 = Instant::now();
        let mut m = Model::new(true);
        assert_eq!(m.view().size(), (52.0, 32.0));
        state(&mut m, PipelineState::Recording, t0);
        let rec = m.view().size().0;
        state(&mut m, PipelineState::Transcribing, t0);
        let tr = m.view().size().0;
        assert!(rec > tr && rec < 200.0, "recording {rec}");
        assert!(tr > 100.0 && tr < 160.0, "transcribing {tr}");
        state(&mut m, PipelineState::Idle, t0);
        m.on_event(
            &Event::Error {
                stage: "engine".into(),
                message: "x".repeat(500),
            },
            t0,
        );
        let w = m.view().size().0;
        assert!(w <= 440.0, "error width {w}");
        let short = View::new(Kind::Dropped, "No").size().0;
        assert_eq!(short, 96.0, "never narrower than 96");
    }

    #[test]
    fn serializes_for_the_frontend() {
        let v = serde_json::to_value(View::new(Kind::Recording, "Recording")).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"kind": "recording", "text": "Recording", "interactive": false})
        );
    }
}
