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
/// microphone, the engine (missing: the take was refused), the transcription (the repeated-words note is one), the paste. Not: a dropped take (you released the
/// key yourself), the time limit (it plays its own sound), a refused hotkey or setting (you are looking at the
/// settings), refinement (the text is pasted anyway).
pub fn needs_user(event: &Event, waiting: bool) -> bool {
    match event {
        Event::PasteHeld { .. } => !waiting,
        Event::PendingPaste { .. } => true,
        Event::Error { stage, .. } => {
            matches!(
                stage.as_str(),
                "microphone" | "engine" | "transcription" | "paste"
            )
        }
        _ => false,
    }
}

/// The cue to give for `event` under `alert`: nothing when the event is no call for the user.
pub fn cue_for(alert: Alert, event: &Event, waiting: bool) -> Cue {
    if !needs_user(event, waiting) {
        return Cue::default();
    }
    let mut cue = alert.cue();
    // A paste that may be lost: the overlay is not visible over a fullscreen game, so the sound is always on.
    if matches!(event, Event::Error { message, .. } if message == crate::core::paste::UNCONFIRMED_NOTE)
    {
        cue.sound = true;
    }
    cue
}

/// The screen flash is one decay of `modules.overlay.flash_ms`, one of these; the window stays a little longer
/// (`hide_after`) and goes.
pub const FLASH_CHOICES: [u32; 5] = [100, 150, 250, 400, 600];
pub const FLASH_MS: u32 = 150;
/// At most one screen flash in this time, so nothing repeats (photosensitivity: under three flashes a second).
pub const FLASH_GAP: Duration = Duration::from_secs(1);
/// The default tint, a soft amber. At most 30 % opaque whatever the colour: a dark screen stays dark.
const TINT: (u8, u8, u8) = (255, 176, 48);
const PEAK: f64 = 0.30;
const STEPS: usize = 10;
/// How fast the logarithmic fall-off drops: under 40 % of the peak after a quarter of the time.
const BEND: f64 = 40.0;

/// The stored duration if it is one of the choices, else the default.
pub fn flash_ms(stored: u32) -> u32 {
    if FLASH_CHOICES.contains(&stored) {
        stored
    } else {
        FLASH_MS
    }
}

/// When the window goes again.
pub fn hide_after(stored: u32) -> Duration {
    Duration::from_millis(u64::from(flash_ms(stored)) + 100)
}

/// `#rrggbb` as stored by the colour input; anything else is the default amber.
fn tint(hex: &str) -> (u8, u8, u8) {
    let byte = |i: usize| {
        hex.get(i..i + 2)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
    };
    match (
        hex.len() == 7 && hex.starts_with('#'),
        byte(1),
        byte(3),
        byte(5),
    ) {
        (true, Some(r), Some(g), Some(b)) => (r, g, b),
        _ => TINT,
    }
}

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

/// The grid window shows its lines (move mode, and nothing else); every other state is the tint only. The window is
/// hidden with the lines off (`GRID_OFF`, before `hide`), so a flash never shows a leftover frame of them.
pub const GRID_ON: &str = "document.documentElement.toggleAttribute('data-grid',true);document.getAnimations().forEach(a=>a.cancel())";
pub const GRID_OFF: &str = "document.documentElement.toggleAttribute('data-grid',false)";

/// The script that plays the flash in the page of the grid window (`flash` in main.ts): in `hex`, over `stored` ms.
pub fn flash_script(hex: &str, stored: u32) -> String {
    let (r, g, b) = tint(hex);
    let args =
        json!({"ms": flash_ms(stored), "rgb": format!("rgb({r} {g} {b})"), "frames": frames()});
    format!("window.flash&&window.flash({args})")
}

/// `modules.overlay.tone_pitch`: scales both sweep ends of the tone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pitch {
    Low,
    #[default]
    Mid,
    High,
}

pub const TONE_VOLUME: u32 = 30;
pub const TONE_MS: u32 = 100;

/// The recording tone, played by the page of the grid window (its own entry in the volume mixer; the old app's Web
/// Audio recipe): 600 to 800 Hz rising, 800 to 600 falling (x0.75 low, x1.33 high), `ms` long (60 to 250), gain
/// `volume` percent (10 to 100), fades in and out of a tenth of the length each. Inputs are clamped. One shared AudioContext.
pub fn tone_script(rising: bool, volume: u32, pitch: Pitch, ms: u32) -> String {
    let k = match pitch {
        Pitch::Low => 0.75,
        Pitch::Mid => 1.0,
        Pitch::High => 1.33,
    };
    let hz = |f: f64| (f * k).round() as u32;
    let (a, b) = if rising {
        (hz(600.0), hz(800.0))
    } else {
        (hz(800.0), hz(600.0))
    };
    let ms = ms.clamp(60, 250);
    let (len, fade) = (f64::from(ms) / 1000.0, f64::from(ms) / 10000.0);
    let gain = f64::from(volume.clamp(10, 100)) / 100.0;
    format!(
        "(()=>{{const c=window.tc??=new AudioContext(),t=c.currentTime,o=c.createOscillator(),g=c.createGain();c.resume();\
         o.connect(g);g.connect(c.destination);o.frequency.setValueAtTime({a},t);o.frequency.linearRampToValueAtTime({b},t+{len});\
         g.gain.setValueAtTime(0,t);g.gain.linearRampToValueAtTime({gain},t+{fade});g.gain.setValueAtTime({gain},t+{len}-{fade});\
         g.gain.linearRampToValueAtTime(0,t+{len});o.start(t);o.stop(t+{len})}})()"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::tolerant_from_value;

    #[test]
    fn tone_script_sweeps_both_ways() {
        let up = tone_script(true, TONE_VOLUME, Pitch::Mid, TONE_MS);
        assert!(
            up.contains("setValueAtTime(600,t)")
                && up.contains("linearRampToValueAtTime(800,t+0.1)")
                && up.contains("linearRampToValueAtTime(0.3,t+0.01)")
        );
        let down = tone_script(false, TONE_VOLUME, Pitch::Mid, TONE_MS);
        assert!(
            down.contains("setValueAtTime(800,t)")
                && down.contains("linearRampToValueAtTime(600,t+0.1)")
        );
    }

    #[test]
    fn tone_script_takes_pitch_and_clamps() {
        let low = tone_script(true, 30, Pitch::Low, 100);
        assert!(
            low.contains("setValueAtTime(450,t)")
                && low.contains("linearRampToValueAtTime(600,t+0.1)")
        );
        let high = tone_script(false, 30, Pitch::High, 100);
        assert!(
            high.contains("setValueAtTime(1064,t)")
                && high.contains("linearRampToValueAtTime(798,t+0.1)")
        );
        let loud = tone_script(true, 900, Pitch::Mid, 5000);
        assert!(
            loud.contains("linearRampToValueAtTime(1,t+0.025)") && loud.contains("o.stop(t+0.25)")
        );
        let soft = tone_script(true, 0, Pitch::Mid, 0);
        assert!(
            soft.contains("linearRampToValueAtTime(0.1,t+0.006)")
                && soft.contains("o.stop(t+0.06)")
        );
    }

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
    fn an_unconfirmed_paste_always_sounds() {
        let lost = error("paste", crate::core::paste::UNCONFIRMED_NOTE);
        assert_eq!(on(Alert::Off, &lost, false), ["sound"]);
        assert_eq!(on(Alert::Bar, &lost, false), ["bar", "sound"]);
        assert_eq!(on(Alert::Screen, &lost, false), ["sound", "screen"]);
        assert_eq!(on(Alert::ScreenSound, &lost, false), ["sound", "screen"]);
        // Another paste error follows the setting.
        assert!(on(Alert::Off, &error("paste", "blocked"), false).is_empty());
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
    fn the_flash_is_one_soft_decay() {
        let f = frames();
        assert_eq!(f.first(), Some(&[0.0, PEAK]), "starts at its peak");
        assert_eq!(f.last(), Some(&[1.0, 0.0]), "ends clear");
        assert!(f.windows(2).all(|w| w[1][1] < w[0][1]), "only falls");
        assert!(
            f.iter().all(|[_, a]| *a <= 0.35),
            "soft: at most 35 % opaque, whatever the colour"
        );
        assert!(decay(0.25) < 0.4, "the fall-off is fast: {}", decay(0.25));
        assert!(decay(0.25) > decay(0.5), "and goes on");
        assert!(
            FLASH_GAP >= Duration::from_millis(500),
            "under three a second"
        );
        assert!(FLASH_CHOICES.iter().all(|ms| *ms <= 600));
    }

    #[test]
    fn colour_and_duration_default_and_tolerate_junk() {
        // The default is the soft amber and 150 ms.
        let script = flash_script("", 150);
        assert!(script.starts_with("window.flash&&window.flash({"));
        assert!(script.contains("\"ms\":150") && script.contains("rgb(255 176 48)"));
        let (r, g, b) = TINT;
        assert!(r > g && g > b && b <= 80, "amber");
        // Junk colours fall back; the owner's own choice, white too, is kept.
        for junk in [
            "amber",
            "#fff",
            "#12345",
            "#12345g",
            "ffffff",
            "#ffffffff",
            "é",
        ] {
            assert_eq!(tint(junk), TINT, "{junk}");
        }
        assert_eq!(tint("#FFFFFF"), (255, 255, 255));
        assert_eq!(tint("#0a0B0c"), (10, 11, 12));
        assert!(flash_script("#ffffff", 150).contains("rgb(255 255 255)"));
        // Only the listed durations; the hide deadline follows with a margin.
        for ms in FLASH_CHOICES {
            assert_eq!(flash_ms(ms), ms);
            assert_eq!(hide_after(ms), Duration::from_millis(u64::from(ms) + 100));
        }
        for junk in [0, 1, 99, 151, 5000, u32::MAX] {
            assert_eq!(flash_ms(junk), 150, "{junk}");
        }
        assert!(flash_script("#ffffff", 600).contains("\"ms\":600"));
        assert!(flash_script("#ffffff", 7).contains("\"ms\":150"));
        // The peak never changes with the colour or the length.
        assert_eq!(frames().first(), Some(&[0.0, 0.30]));
    }
}
