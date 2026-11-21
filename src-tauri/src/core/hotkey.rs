//! Global hotkeys: push-to-talk (hold) and toggle.
//!
//! `tauri-plugin-global-shortcut` 2.4.1 uses `global-hotkey` 0.8.0, which
//! reports `Released`: after `WM_HOTKEY` it polls `GetAsyncKeyState` of the
//! main key every 50 ms on a short-lived thread, only while the key is held.
//! No keyboard hook, no timer at idle. The old app's vendored patch (busy
//! loop without sleep, low-bit check) is not needed: 0.8.0 sleeps 50 ms per
//! poll upstream (tauri-apps/global-hotkey#176). Release is reported up to
//! about 50 ms late, covered by the grace time.

use std::str::FromStr;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyEvent {
    PttDown,
    PttUp,
    Toggle,
}

pub fn parse(s: &str) -> Result<Shortcut, String> {
    Shortcut::from_str(s).map_err(|e| format!("hotkey '{s}': {e}"))
}

pub fn validate(ptt: &str, toggle: &str) -> Result<(), String> {
    let (a, b) = (parse(ptt)?, parse(toggle)?);
    if a == b {
        return Err("Push-to-talk and toggle need different hotkeys.".into());
    }
    Ok(())
}

/// Replace all registrations. Errors name the hotkey that another app holds.
pub fn register(
    app: &AppHandle,
    ptt: &str,
    toggle: &str,
    sink: impl Fn(HotkeyEvent) + Send + Sync + Clone + 'static,
) -> Result<(), String> {
    validate(ptt, toggle)?;
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let mut errors = Vec::new();
    let s = sink.clone();
    if let Err(e) = gs.on_shortcut(parse(ptt)?, move |_, _, ev| {
        s(match ev.state {
            ShortcutState::Pressed => HotkeyEvent::PttDown,
            ShortcutState::Released => HotkeyEvent::PttUp,
        })
    }) {
        errors.push(format!("{ptt} is in use by another app ({e})"));
    }
    if let Err(e) = gs.on_shortcut(parse(toggle)?, move |_, _, ev| {
        if ev.state == ShortcutState::Pressed {
            sink(HotkeyEvent::Toggle)
        }
    }) {
        errors.push(format!("{toggle} is in use by another app ({e})"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::Settings;

    #[test]
    fn defaults_parse_and_differ_from_old_app() {
        let s = Settings::default();
        validate(&s.hotkey_ptt, &s.hotkey_toggle).unwrap();
        for old in ["CommandOrControl+Shift+Space", "CommandOrControl+Shift+M"] {
            assert_ne!(parse(&s.hotkey_ptt).unwrap(), parse(old).unwrap());
            assert_ne!(parse(&s.hotkey_toggle).unwrap(), parse(old).unwrap());
        }
    }

    #[test]
    fn rejects_bad_and_equal() {
        assert!(validate("Ctrl+Nope", "F8").is_err());
        assert!(validate("Ctrl+Alt+Space", "control+alt+space").is_err());
    }
}
