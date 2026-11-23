//! Global hotkeys: push-to-talk (hold) and toggle, plus Esc while recording.
//!
//! `tauri-plugin-global-shortcut` 2.4.1 uses `global-hotkey` 0.8.0, which
//! reports `Released`: after `WM_HOTKEY` it polls `GetAsyncKeyState` of the
//! main key every 50 ms on a short-lived thread, only while the key is held.
//! No keyboard hook, no timer at idle. The old app's vendored patch (busy
//! loop without sleep, low-bit check) is not needed: 0.8.0 sleeps 50 ms per
//! poll upstream (tauri-apps/global-hotkey#176). Release is reported up to
//! about 50 ms late, covered by the grace time.
//!
//! Re-registration is all or nothing: if a new pair fails, the old pair is
//! registered again and the error names the field.

use serde::Serialize;
use std::str::FromStr;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyEvent {
    PttDown,
    PttUp,
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ptt,
    Toggle,
}

/// Error for the settings window: which field, and one readable sentence.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FieldError {
    pub field: Option<String>,
    pub message: String,
}

impl FieldError {
    pub fn new(field: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            field: field.map(str::to_string),
            message: message.into(),
        }
    }
}

pub fn parse(s: &str) -> Result<Shortcut, String> {
    Shortcut::from_str(s).map_err(|_| format!("'{s}' is not a valid key combination."))
}

pub fn validate(ptt: &str, toggle: &str) -> Result<(), FieldError> {
    let a = parse(ptt).map_err(|m| FieldError::new(Some("hotkey_ptt"), m))?;
    let b = parse(toggle).map_err(|m| FieldError::new(Some("hotkey_toggle"), m))?;
    if a == b {
        return Err(FieldError::new(
            Some("hotkey_toggle"),
            "Push-to-talk and toggle need different hotkeys.",
        ));
    }
    Ok(())
}

/// Where shortcuts are registered; the plugin in the app, a fake in tests.
pub trait ShortcutHost {
    fn unregister_all(&self);
    fn register(&self, shortcut: Shortcut, kind: Kind) -> Result<(), ()>;
}

/// Register `new` (ptt, toggle). On any failure, restore `old` and name the field.
pub fn register_pair(
    host: &impl ShortcutHost,
    new: (&str, &str),
    old: Option<(&str, &str)>,
) -> Result<(), FieldError> {
    validate(new.0, new.1)?;
    host.unregister_all();
    let attempt = [
        (new.0, Kind::Ptt, "hotkey_ptt"),
        (new.1, Kind::Toggle, "hotkey_toggle"),
    ]
    .into_iter()
    .try_for_each(|(combo, kind, field)| {
        let sc = parse(combo).map_err(|m| FieldError::new(Some(field), m))?;
        host.register(sc, kind).map_err(|()| {
            FieldError::new(
                Some(field),
                format!("{combo} is already used by another program. Choose another combination."),
            )
        })
    });
    if let Err(e) = attempt {
        host.unregister_all();
        if let Some((ptt, toggle)) = old {
            for (combo, kind) in [(ptt, Kind::Ptt), (toggle, Kind::Toggle)] {
                let back = parse(combo).ok().map(|sc| host.register(sc, kind));
                if back != Some(Ok(())) {
                    log::warn!("hotkeys: could not restore {combo}");
                }
            }
        }
        return Err(e);
    }
    Ok(())
}

/// The plugin, with `sink` receiving press and release.
pub struct PluginHost<F> {
    pub app: AppHandle,
    pub sink: F,
}

impl<F: Fn(HotkeyEvent) + Send + Sync + Clone + 'static> ShortcutHost for PluginHost<F> {
    fn unregister_all(&self) {
        let _ = self.app.global_shortcut().unregister_all();
    }

    fn register(&self, shortcut: Shortcut, kind: Kind) -> Result<(), ()> {
        let sink = self.sink.clone();
        self.app
            .global_shortcut()
            .on_shortcut(shortcut, move |_, _, ev| match (kind, ev.state) {
                (Kind::Ptt, ShortcutState::Pressed) => sink(HotkeyEvent::PttDown),
                (Kind::Ptt, ShortcutState::Released) => sink(HotkeyEvent::PttUp),
                (Kind::Toggle, ShortcutState::Pressed) => sink(HotkeyEvent::Toggle),
                (Kind::Toggle, ShortcutState::Released) => {}
            })
            .map_err(|e| log::warn!("hotkeys: register failed: {e}"))
    }
}

/// True when `combo` can be used: free, or already ours. Registers it for a
/// moment and releases it again; takes nothing over.
pub fn probe(app: &AppHandle, combo: &str) -> Result<bool, String> {
    let sc = parse(combo)?;
    let gs = app.global_shortcut();
    if gs.is_registered(sc) {
        return Ok(true);
    }
    match gs.register(sc) {
        Ok(()) => {
            let _ = gs.unregister(sc);
            Ok(true)
        }
        Err(_) => Ok(false),
    }
}

/// Esc cancels a take. Registered only while recording, so Esc works
/// normally in every app the rest of the time.
pub fn set_escape(app: &AppHandle, on: bool, cancel: impl Fn() + Send + Sync + 'static) {
    let gs = app.global_shortcut();
    let esc = Shortcut::new(None, tauri_plugin_global_shortcut::Code::Escape);
    if on && !gs.is_registered(esc) {
        let r = gs.on_shortcut(esc, move |_, _, ev| {
            if ev.state == ShortcutState::Pressed {
                cancel();
            }
        });
        if let Err(e) = r {
            log::info!("hotkeys: Esc not available while recording ({e})");
        }
    } else if !on && gs.is_registered(esc) {
        let _ = gs.unregister(esc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::Settings;
    use std::cell::RefCell;
    use std::collections::HashSet;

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
        assert_eq!(
            validate("Ctrl+Nope", "F8").unwrap_err().field.as_deref(),
            Some("hotkey_ptt")
        );
        assert_eq!(
            validate("Ctrl+Alt+Space", "control+alt+space")
                .unwrap_err()
                .field
                .as_deref(),
            Some("hotkey_toggle")
        );
    }

    /// German keyboard (the owner, 2026-11-23): a stored "Ctrl+Y" must fire on
    /// the key labelled Y. `global-hotkey` 0.8.0 turns the text "Y" into
    /// `Code::KeyY` and registers `VK_Y`; Windows assigns virtual keys by the
    /// active layout, so `VK_Y` is the key that types "y" (QWERTZ: bottom
    /// left, where QWERTY has Z). The frontend must store the character of
    /// the layout (`event.key`), not the physical position (`event.code`).
    #[cfg(windows)]
    #[test]
    fn letters_register_the_virtual_key_of_their_character() {
        use tauri_plugin_global_shortcut::Code;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            RegisterHotKey, UnregisterHotKey, VkKeyScanW, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
            MOD_SHIFT,
        };
        // Text -> code, by letter.
        assert_eq!(parse("Ctrl+Y").unwrap().key, Code::KeyY);
        assert_eq!(parse("Ctrl+Z").unwrap().key, Code::KeyZ);
        // Layout: the key that types a letter has the virtual key of that letter.
        for c in 'a'..='z' {
            let vk = unsafe { VkKeyScanW(c as u16) };
            if vk != -1 {
                assert_eq!(vk & 0xFF, c.to_ascii_uppercase() as i16, "{c}");
            }
        }
        // Code -> registered virtual key, end to end: after the library
        // registered "<mods>+Y", Windows refuses VK_Y with the same modifiers
        // and still grants VK_Z. First combination no other program holds.
        let manager = global_hotkey::GlobalHotKeyManager::new().unwrap();
        let candidates = [
            ("Ctrl+Alt+Shift+Y", MOD_CONTROL | MOD_ALT | MOD_SHIFT),
            ("Ctrl+Alt+Y", MOD_CONTROL | MOD_ALT),
            ("Alt+Shift+Y", MOD_ALT | MOD_SHIFT),
        ];
        let Some((y, mods)) = candidates.iter().find_map(|(text, mods)| {
            let sc = parse(text).unwrap();
            manager.register(sc).is_ok().then_some((sc, *mods))
        }) else {
            println!("every candidate is held by another program; mapping not checked");
            return;
        };
        let mods = mods | MOD_NOREPEAT;
        let try_vk = |vk: u8| {
            let ok = unsafe { RegisterHotKey(std::ptr::null_mut(), 0x7F31, mods, vk as u32) } != 0;
            if ok {
                unsafe { UnregisterHotKey(std::ptr::null_mut(), 0x7F31) };
            }
            ok
        };
        let (y_free, z_free) = (try_vk(b'Y'), try_vk(b'Z'));
        let _ = manager.unregister(y);
        assert!(!y_free, "\"Y\" registered VK_Y");
        println!("{y:?}: VK_Y taken by it, VK_Z free: {z_free}");
    }

    /// Registers everything except the combinations in `taken`.
    struct Fake {
        taken: Vec<Shortcut>,
        active: RefCell<HashSet<Shortcut>>,
    }

    impl ShortcutHost for Fake {
        fn unregister_all(&self) {
            self.active.borrow_mut().clear();
        }
        fn register(&self, sc: Shortcut, _: Kind) -> Result<(), ()> {
            if self.taken.contains(&sc) {
                return Err(());
            }
            self.active.borrow_mut().insert(sc);
            Ok(())
        }
    }

    #[test]
    fn failed_pair_restores_the_old_one() {
        let host = Fake {
            taken: vec![parse("F9").unwrap()],
            active: RefCell::new(HashSet::new()),
        };
        register_pair(&host, ("Ctrl+Alt+D", "Ctrl+Alt+Shift+D"), None).unwrap();
        let e = register_pair(
            &host,
            ("F8", "F9"),
            Some(("Ctrl+Alt+D", "Ctrl+Alt+Shift+D")),
        )
        .unwrap_err();
        assert_eq!(e.field.as_deref(), Some("hotkey_toggle"));
        assert!(e.message.starts_with("F9 is already used"), "{}", e.message);
        let active = host.active.borrow();
        assert!(active.contains(&parse("Ctrl+Alt+D").unwrap()));
        assert!(active.contains(&parse("Ctrl+Alt+Shift+D").unwrap()));
        assert!(
            !active.contains(&parse("F8").unwrap()),
            "half of the new pair is gone"
        );
    }
}
