//! Global hotkeys: push-to-talk (hold), toggle and "paste last dictation", plus Esc while recording or while a
//! dictation waits for a text field.
//! `global-hotkey` 0.8.0 reports the release by polling the held key every
//! 50 ms on a short-lived thread (no hook, no timer at idle; up to 50 ms
//! late, covered by the grace time). Re-registration is all or nothing: if
//! a new set fails, the old set comes back and the error names the field.

use crate::core::pending::PendingPaste;
use crate::core::pipeline::{Input, Pipeline, PipelineState};
use crate::core::settings::Settings;
use crate::core::Lock;
use serde::Serialize;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Shortcut, ShortcutState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ptt,
    Toggle,
    PasteLast,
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

/// The hotkeys of `s` with their kind and the name of the setting.
fn set(s: &Settings) -> [(&str, Kind, &'static str); 3] {
    [
        (&s.hotkey_ptt, Kind::Ptt, "hotkey_ptt"),
        (&s.hotkey_toggle, Kind::Toggle, "hotkey_toggle"),
        (&s.hotkey_paste_last, Kind::PasteLast, "hotkey_paste_last"),
    ]
}

/// Every combination parses and no two are the same; the later one is named.
pub fn validate(s: &Settings) -> Result<(), FieldError> {
    let mut seen: Vec<Shortcut> = Vec::new();
    for (combo, _, field) in set(s) {
        let sc = parse(combo).map_err(|m| FieldError::new(Some(field), m))?;
        if seen.contains(&sc) {
            let m = "Every hotkey needs its own combination.";
            return Err(FieldError::new(Some(field), m));
        }
        seen.push(sc);
    }
    Ok(())
}

/// Where shortcuts are registered; the plugin in the app, a fake in tests.
pub trait ShortcutHost {
    fn unregister_all(&self);
    fn register(&self, shortcut: Shortcut, kind: Kind) -> Result<(), ()>;
}

/// Register the hotkeys of `new`. On any failure, restore `old` and name the field.
pub fn register_all(
    host: &impl ShortcutHost,
    new: &Settings,
    old: Option<&Settings>,
) -> Result<(), FieldError> {
    validate(new)?;
    host.unregister_all();
    let attempt = set(new).into_iter().try_for_each(|(combo, kind, field)| {
        let sc = parse(combo).map_err(|m| FieldError::new(Some(field), m))?;
        host.register(sc, kind).map_err(|()| {
            FieldError::new(
                Some(field),
                format!("{combo} is already used by another program. Choose another combination."),
            )
        })
    });
    attempt.inspect_err(|_| {
        host.unregister_all();
        for (combo, kind, _) in old.map(set).into_iter().flatten() {
            let back = parse(combo).ok().map(|sc| host.register(sc, kind));
            if back != Some(Ok(())) {
                log::warn!("hotkeys: could not restore {combo}");
            }
        }
    })
}

/// The plugin; press and release go to the pipeline.
pub struct PluginHost(pub AppHandle, pub Arc<Pipeline>);

impl ShortcutHost for PluginHost {
    fn unregister_all(&self) {
        let _ = self.0.global_shortcut().unregister_all();
    }

    fn register(&self, shortcut: Shortcut, kind: Kind) -> Result<(), ()> {
        let p = self.1.clone();
        self.0
            .global_shortcut()
            .on_shortcut(shortcut, move |_, _, ev| {
                log::info!("hotkeys: {kind:?} {:?} at {} ms", ev.state, p.now_ms());
                match (kind, ev.state) {
                    (Kind::Ptt, ShortcutState::Pressed) => p.send(Input::PttDown(p.now_ms())),
                    (Kind::Ptt, ShortcutState::Released) => p.send(Input::PttUp(p.now_ms())),
                    (Kind::Toggle, ShortcutState::Pressed) => p.send(Input::Toggle(p.now_ms())),
                    (Kind::PasteLast, ShortcutState::Pressed) => p.paste_last(),
                    (Kind::Toggle | Kind::PasteLast, ShortcutState::Released) => {}
                }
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

/// Esc while recording: the plugin in the app, a fake in tests.
pub trait EscapeHost {
    fn wanted(&self) -> bool;
    fn registered(&self) -> bool;
    fn set(&self, on: bool);
}

static ESCAPE: Mutex<()> = Mutex::new(());

/// Esc cancels a take or a waiting paste; registered only then, so it works normally
/// in every app otherwise. The wish is read inside the lock: a thread started
/// for Recording cannot run after the one for the Idle that followed.
pub fn sync_escape(host: &impl EscapeHost) {
    let _one = ESCAPE.locked();
    let on = host.wanted();
    if on != host.registered() {
        host.set(on);
    }
}

pub struct PluginEscape(pub AppHandle, pub Arc<Pipeline>, pub Arc<PendingPaste>);

impl EscapeHost for PluginEscape {
    fn wanted(&self) -> bool {
        self.1.state() == PipelineState::Recording || self.2.active()
    }

    fn registered(&self) -> bool {
        let esc = Shortcut::new(None, Code::Escape);
        self.0.global_shortcut().is_registered(esc)
    }

    fn set(&self, on: bool) {
        let (gs, p, pending) = (self.0.global_shortcut(), self.1.clone(), self.2.clone());
        let esc = Shortcut::new(None, Code::Escape);
        if !on {
            let _ = gs.unregister(esc);
        } else if let Err(e) = gs.on_shortcut(esc, move |_, _, ev| {
            if ev.state == ShortcutState::Pressed {
                p.cancel_take();
                pending.cancel("cancelled");
            }
        }) {
            log::info!("hotkeys: Esc not available while recording or waiting ({e})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::Settings;
    use std::cell::RefCell;
    use std::collections::HashSet;

    /// Esc as the plugin has it; registering takes a while (the main thread).
    struct FakeEsc {
        recording: std::sync::atomic::AtomicBool,
        on: std::sync::atomic::AtomicBool,
    }

    impl EscapeHost for FakeEsc {
        fn wanted(&self) -> bool {
            self.recording.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn registered(&self) -> bool {
            self.on.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn set(&self, on: bool) {
            std::thread::sleep(std::time::Duration::from_millis(150));
            self.on.store(on, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Recording, then Idle a few ms later (microphone failed, key too short):
    /// the thread for Idle must not finish before the one for Recording.
    #[test]
    fn esc_is_off_when_the_take_ended_before_it_was_registered() {
        use std::sync::atomic::Ordering::SeqCst;
        let host = Arc::new(FakeEsc {
            recording: true.into(),
            on: false.into(),
        });
        let h = host.clone();
        let first = std::thread::spawn(move || sync_escape(&*h));
        std::thread::sleep(std::time::Duration::from_millis(40));
        host.recording.store(false, SeqCst);
        let h = host.clone();
        let second = std::thread::spawn(move || sync_escape(&*h));
        first.join().unwrap();
        second.join().unwrap();
        assert!(!host.on.load(SeqCst), "Esc stayed registered at idle");
    }

    #[test]
    fn defaults_parse_and_differ_from_old_app() {
        let s = Settings::default();
        validate(&s).unwrap();
        for old in ["CommandOrControl+Shift+Space", "CommandOrControl+Shift+M"] {
            assert_ne!(parse(&s.hotkey_ptt).unwrap(), parse(old).unwrap());
            assert_ne!(parse(&s.hotkey_toggle).unwrap(), parse(old).unwrap());
            assert_ne!(parse(&s.hotkey_paste_last).unwrap(), parse(old).unwrap());
        }
    }

    #[test]
    fn rejects_bad_and_equal() {
        let with = |ptt: &str, toggle: &str, paste: &str| Settings {
            hotkey_ptt: ptt.into(),
            hotkey_toggle: toggle.into(),
            hotkey_paste_last: paste.into(),
            ..Settings::default()
        };
        let field = |s: Settings| validate(&s).unwrap_err().field;
        assert_eq!(
            field(with("Ctrl+Nope", "F8", "F7")).as_deref(),
            Some("hotkey_ptt")
        );
        assert_eq!(
            field(with("F8", "F9", "Nope")).as_deref(),
            Some("hotkey_paste_last")
        );
        let same = with("Ctrl+Alt+Space", "control+alt+space", "F7");
        assert_eq!(field(same).as_deref(), Some("hotkey_toggle"));
        // The new one clashes with the first, not with the second.
        let third = with("Ctrl+Alt+Space", "F8", "Ctrl+Alt+Space");
        assert_eq!(field(third).as_deref(), Some("hotkey_paste_last"));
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
    fn three_distinct_hotkeys_register_and_a_failed_set_restores_the_old_one() {
        let host = Fake {
            taken: vec![parse("F9").unwrap()],
            active: RefCell::new(HashSet::new()),
        };
        let old = Settings::default();
        register_all(&host, &old, None).unwrap();
        let kinds: Vec<_> = set(&old).iter().map(|(_, k, _)| *k).collect();
        assert_eq!(kinds, [Kind::Ptt, Kind::Toggle, Kind::PasteLast]);
        assert_eq!(host.active.borrow().len(), 3, "three distinct hotkeys");
        let new = Settings {
            hotkey_ptt: "F8".into(),
            hotkey_toggle: "F7".into(),
            hotkey_paste_last: "F9".into(),
            ..Settings::default()
        };
        let e = register_all(&host, &new, Some(&old)).unwrap_err();
        assert_eq!(e.field.as_deref(), Some("hotkey_paste_last"));
        assert!(e.message.starts_with("F9 is already used"), "{}", e.message);
        let active = host.active.borrow();
        for (combo, _, _) in set(&old) {
            assert!(active.contains(&parse(combo).unwrap()), "{combo} is back");
        }
        assert_eq!(active.len(), 3, "nothing of the new set is left");
    }
}
