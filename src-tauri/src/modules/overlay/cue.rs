//! The attention cue: how the overlay tells you that something needs you, and for which events. Pure, so the
//! choice and the screen flash's curve are tested without a desktop (the window glue is in `mod.rs`).

use crate::core::events::Event;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;

/// `modules.overlay.alert`: what happens when something needs the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alert {
    Off,
    /// The card or meter flashes (the 0.7.18 behaviour).
    #[default]
    Bar,
    Sound,
    Screen,
    ScreenSound,
}

/// The parts of a cue that are on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cue {
    pub bar: bool,
    pub sound: bool,
    pub screen: bool,
}

impl Alert {
    pub fn cue(self) -> Cue {
        Cue {
            bar: self == Self::Bar,
            sound: matches!(self, Self::Sound | Self::ScreenSound),
            screen: matches!(self, Self::Screen | Self::ScreenSound),
        }
    }
}

/// Does this event need the user, whose eyes may be elsewhere? A paste held back, a dictation that waits for a text
/// field (`waiting`: one already does, its countdown says so), and what fails or is cut during a take: the
/// microphone, the transcription (the repeated-words note is one), the paste. Not: a dropped take (you released the
/// key yourself), the time limit (it plays its own sound), a refused hotkey or setting (you are looking at the
/// settings), refinement (the text is pasted anyway).
pub fn needs_user(event: &Event, waiting: bool) -> bool {
    match event {
        Event::PasteHeld { .. } => !waiting,
        Event::PendingPaste { .. } => true,
        Event::Error { stage, .. } => {
            matches!(stage.as_str(), "microphone" | "transcription" | "paste")
        }
        _ => false,
    }
}

/// The cue to give for `event` under `alert`: nothing when the event is no call for the user.
pub fn cue_for(alert: Alert, event: &Event, waiting: bool) -> Cue {
    if needs_user(event, waiting) {
        alert.cue()
    } else {
        Cue::default()
    }
}

/// The screen flash is one decay of this length, the window stays a little longer (`HIDE_AFTER`) and goes.
const FLASH_MS: u64 = 150;
pub const HIDE_AFTER: Duration = Duration::from_millis(FLASH_MS + 100);
/// At most one screen flash in this time, so nothing repeats (photosensitivity: under three flashes a second).
pub const FLASH_GAP: Duration = Duration::from_secs(1);
/// A soft amber, at most 30 % opaque: never white, and a dark screen stays dark.
const TINT: (u8, u8, u8) = (255, 176, 48);
const PEAK: f64 = 0.30;
const STEPS: usize = 10;
/// How fast the logarithmic fall-off drops: under 40 % of the peak after a quarter of the time.
const BEND: f64 = 40.0;

/// 1 at the start, 0 at the end (`t` 0 to 1): falls fast first, then lingers.
fn decay(t: f64) -> f64 {
    1.0 - (1.0 + BEND * t).ln() / (1.0 + BEND).ln()
}

/// `(time share, opacity)` pairs of the whole flash.
fn frames() -> Vec<[f64; 2]> {
    let at = |i: usize| i as f64 / STEPS as f64;
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    (0..=STEPS)
        .map(|i| [at(i), round(PEAK * decay(at(i)))])
        .collect()
}

/// The grid window shows its lines (move mode); the flash turns them off (`flash` in main.ts).
pub const GRID_ON: &str = "document.documentElement.toggleAttribute('data-grid',true)";

/// The script that plays the flash in the page of the grid window (`flash` in main.ts).
pub fn flash_script() -> String {
    let (r, g, b) = TINT;
    let args = json!({"ms": FLASH_MS, "rgb": format!("rgb({r} {g} {b})"), "frames": frames()});
    format!("window.flash&&window.flash({args})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::tolerant_from_value;

    fn on(alert: Alert, e: &Event, waiting: bool) -> Vec<&'static str> {
        let c = cue_for(alert, e, waiting);
        [(c.bar, "bar"), (c.sound, "sound"), (c.screen, "screen")]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect()
    }
    fn error(stage: &str, message: &str) -> Event {
        Event::Error {
            stage: stage.into(),
            message: message.into(),
        }
    }

    #[test]
    fn each_choice_gives_its_parts() {
        let held = Event::PasteHeld { hotkey: "x".into() };
        assert!(on(Alert::Off, &held, false).is_empty());
        assert_eq!(on(Alert::Bar, &held, false), ["bar"]);
        assert_eq!(on(Alert::Sound, &held, false), ["sound"]);
        assert_eq!(on(Alert::Screen, &held, false), ["screen"]);
        assert_eq!(on(Alert::ScreenSound, &held, false), ["sound", "screen"]);
    }

    #[test]
    fn the_events_that_need_the_user() {
        let pending = Event::PendingPaste { until_ms: 1 };
        let held = Event::PasteHeld { hotkey: "x".into() };
        assert!(needs_user(&held, false));
        assert!(!needs_user(&held, true), "the countdown already says it");
        assert!(needs_user(&pending, false));
        assert!(needs_user(&pending, true), "a new wait is new");
        let repeat = error("transcription", crate::core::pipeline::REPEAT_NOTE);
        assert!(needs_user(&repeat, false), "the repeated-words note");
        for stage in ["microphone", "transcription", "paste"] {
            assert!(needs_user(&error(stage, "boom"), false), "{stage}");
        }
        // Not a call for the user.
        let limit = error("recording", crate::core::pipeline::LIMIT_NOTE);
        assert!(
            !needs_user(&limit, false),
            "the time limit has its own sound"
        );
        for stage in ["hotkey", "vad", "history", "refinement", "overlay"] {
            assert!(!needs_user(&error(stage, "boom"), false), "{stage}");
        }
        let dropped = Event::Dropped {
            reason: "too_short".into(),
        };
        assert!(!needs_user(&dropped, false));
        let ended = Event::PendingEnded {
            reason: "pasted".into(),
            window: None,
        };
        assert!(!needs_user(&ended, false));
        assert!(!needs_user(&Event::SettingsChanged, false));
        assert!(on(Alert::ScreenSound, &dropped, false).is_empty());
    }

    #[test]
    fn the_setting_defaults_to_the_bar_and_tolerates_junk() {
        assert_eq!(Alert::default(), Alert::Bar, "today's behaviour");
        let parse = |v| tolerant_from_value(Alert::default(), &v);
        for (name, alert) in [
            ("off", Alert::Off),
            ("bar", Alert::Bar),
            ("sound", Alert::Sound),
            ("screen", Alert::Screen),
            ("screen_sound", Alert::ScreenSound),
        ] {
            assert_eq!(serde_json::from_value::<Alert>(json!(name)).unwrap(), alert);
            assert_eq!(serde_json::to_value(alert).unwrap(), json!(name));
        }
        assert!(serde_json::from_value::<Alert>(json!("loud")).is_err());
        assert_eq!(parse(json!("loud")), Alert::Bar);
    }

    #[test]
    fn the_flash_is_one_soft_amber_decay() {
        let f = frames();
        assert_eq!(f.first(), Some(&[0.0, PEAK]), "starts at its peak");
        assert_eq!(f.last(), Some(&[1.0, 0.0]), "ends clear");
        assert!(f.windows(2).all(|w| w[1][1] < w[0][1]), "only falls");
        assert!(
            f.iter().all(|[_, a]| *a <= 0.35),
            "soft: at most 35 % opaque"
        );
        assert!(decay(0.25) < 0.4, "the fall-off is fast: {}", decay(0.25));
        assert!(decay(0.25) > decay(0.5), "and goes on");
        let (r, g, b) = TINT;
        assert!(r > g && g > b && b <= 80, "amber, never white");
        assert!(FLASH_MS <= 150 && HIDE_AFTER < Duration::from_millis(300));
        assert!(
            FLASH_GAP >= Duration::from_millis(500),
            "under three a second"
        );
        let script = flash_script();
        assert!(script.starts_with("window.flash&&window.flash({"));
        assert!(script.contains("\"ms\":150") && script.contains("rgb(255 176 48)"));
    }
}
