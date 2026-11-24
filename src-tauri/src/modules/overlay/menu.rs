//! Right-click menu of the overlay: a few quick settings, a native popup menu at the cursor.
//!
//! The overlay webview may not change settings (its capability has no `update_settings`). The menu is
//! built and answered in Rust: the page only asks for it (`module_call overlay menu`). A picked item's id
//! goes through `pick`, a fixed list of keys and values; only what passes reaches `update_settings`
//! (app.rs), the same path the settings window uses, so modules start and stop and the boost applies.

use crate::core::settings::Settings;
use serde_json::{json, Value};
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, LogicalPosition, WebviewWindow, Wry};

/// Prefix of every id that changes a setting: `overlay:set:<key>=<value>`.
const SET: &str = "overlay:set:";
/// Id of "Move or resize".
pub const MOVE: &str = "overlay:move";
/// Microphone boost steps offered, dB (the setting allows 0 to 24).
const BOOST_STEPS: [i32; 4] = [0, 6, 12, 18];
/// Modules the menu may switch on and off: settings name, label.
const SWITCHES: [(&str, &str); 3] = [
    ("vad", "Hands-free"),
    ("live_transcript", "Live transcript"),
    ("refinement", "Refinement"),
];

/// The settings patch for a menu id, `None` for anything not on the list.
fn patch_for(id: &str) -> Option<Value> {
    let (key, value) = id.strip_prefix(SET)?.split_once('=')?;
    if key == "mic_gain_db" {
        let db: i32 = value.parse().ok()?;
        return BOOST_STEPS
            .contains(&db)
            .then(|| json!({ "mic_gain_db": db }));
    }
    let on: bool = value.parse().ok()?;
    SWITCHES
        .iter()
        .any(|(m, _)| *m == key)
        .then(|| json!({ "modules": { key: { "enabled": on } } }))
}

/// Hands a picked id's patch to `apply` when it is on the list; `false` (and `apply` not called) otherwise.
pub fn pick(id: &str, apply: impl FnOnce(Value)) -> bool {
    patch_for(id).map(apply).is_some()
}

/// The menu for the settings as they are now. A switch shows only for a module in this build; History
/// only while it is on. "Settings" and "History" reuse the tray's ids, so the tray's handler opens them.
pub fn build(app: &AppHandle, s: &Settings) -> tauri::Result<Menu<Wry>> {
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    for (m, label) in SWITCHES
        .into_iter()
        .filter(|(m, _)| s.modules.contains_key(*m))
    {
        let on = s.module_enabled(m, false);
        let id = format!("{SET}{m}={}", !on);
        items.push(Box::new(CheckMenuItem::with_id(
            app,
            id,
            label,
            true,
            on,
            None::<&str>,
        )?));
    }
    let steps = BOOST_STEPS
        .iter()
        .map(|&db| {
            let label = if db == 0 {
                "Off".into()
            } else {
                format!("+{db} dB")
            };
            let id = format!("{SET}mic_gain_db={db}");
            CheckMenuItem::with_id(app, id, label, true, s.mic_gain_db == db, None::<&str>)
        })
        .collect::<tauri::Result<Vec<_>>>()?;
    let steps: Vec<&dyn IsMenuItem<Wry>> = steps.iter().map(|i| i as _).collect();
    items.push(Box::new(Submenu::with_items(
        app,
        "Microphone boost",
        true,
        &steps,
    )?));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(MenuItem::with_id(
        app,
        MOVE,
        "Move or resize",
        true,
        None::<&str>,
    )?));
    if s.module_enabled("history", false) {
        items.push(Box::new(MenuItem::with_id(
            app,
            "window:history",
            "History",
            true,
            None::<&str>,
        )?));
    }
    items.push(Box::new(MenuItem::with_id(
        app,
        "settings",
        "Settings",
        true,
        None::<&str>,
    )?));
    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|b| b.as_ref()).collect();
    Menu::with_items(app, &refs)
}

/// Shows `menu` at `at` and blocks until it closes. Windows closes a popup menu on a click elsewhere only
/// for the foreground window, and the right-click went to the WebView2 process, so muda's attempt to make
/// the overlay the foreground window may be refused. Two low-level hooks, only while the menu is open,
/// close it on a click outside it and on Esc (which then does not reach the app you type in). Should the
/// overlay have become the foreground window, the window that had it gets it back.
#[cfg(windows)]
pub fn show(window: &WebviewWindow, menu: &Menu<Wry>, at: LogicalPosition<f64>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};
    let own = window.hwnd().map_or(0, |h| h.0 as isize);
    // SAFETY: reads the foreground window; gives it back only to the window that had it.
    let before = unsafe { GetForegroundWindow() } as isize;
    // The hooks run on the thread that set them, which must pump messages: the main thread, whose menu loop does.
    let _ = window.run_on_main_thread(|| hooks(true));
    let _ = window.popup_menu_at(menu, at);
    let _ = window.run_on_main_thread(|| hooks(false));
    let after = unsafe { GetForegroundWindow() } as isize;
    let back = after == own && before != own && before != 0;
    let restored = back && unsafe { SetForegroundWindow(before as _) } != 0;
    log::info!("overlay: menu closed; foreground before {before:#x} after {after:#x} overlay {own:#x} given back {restored}");
}

#[cfg(not(windows))]
pub fn show(window: &WebviewWindow, menu: &Menu<Wry>, at: LogicalPosition<f64>) {
    let _ = window.popup_menu_at(menu, at);
}

#[cfg(windows)]
static HOOKS: [std::sync::atomic::AtomicIsize; 2] =
    [const { std::sync::atomic::AtomicIsize::new(0) }; 2];

/// Sets (or removes) the mouse and keyboard hooks of an open menu. Main thread only.
#[cfg(windows)]
fn hooks(on: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowsHookExW, UnhookWindowsHookEx, HOOKPROC, WH_KEYBOARD_LL, WH_MOUSE_LL,
    };
    let procs: [(_, HOOKPROC); 2] = [
        (WH_MOUSE_LL, Some(on_mouse)),
        (WH_KEYBOARD_LL, Some(on_key)),
    ];
    // SAFETY: this process's own hook procedures; each is removed by the thread that set it.
    unsafe {
        for (slot, (kind, f)) in HOOKS.iter().zip(procs) {
            let old = slot.swap(0, Relaxed);
            if old != 0 {
                UnhookWindowsHookEx(old as _);
            }
            if on {
                slot.store(
                    SetWindowsHookExW(kind, f, GetModuleHandleW(std::ptr::null()), 0) as isize,
                    Relaxed,
                );
            }
        }
    }
}

/// A button pressed anywhere but on a menu (window class #32768) closes the menu; the click goes on.
#[cfg(windows)]
unsafe extern "system" fn on_mouse(code: i32, w: usize, l: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if code >= 0 && matches!(w as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
        let hit = WindowFromPoint((*(l as *const MSLLHOOKSTRUCT)).pt);
        if GetClassLongPtrW(hit, GCW_ATOM) != 32768 {
            EndMenu();
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

/// Esc closes the menu and goes nowhere else.
#[cfg(windows)]
unsafe extern "system" fn on_key(code: i32, w: usize, l: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if code >= 0 && w as u32 == WM_KEYDOWN && (*(l as *const KBDLLHOOKSTRUCT)).vkCode == 0x1B {
        EndMenu();
        return 1;
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_keys_and_values_reach_the_settings() {
        let mut got = Vec::new();
        for id in [
            "overlay:set:mic_gain_db=12",
            "overlay:set:vad=true",
            "overlay:set:live_transcript=false",
            "overlay:set:refinement=true",
        ] {
            assert!(pick(id, |p| got.push(p)), "{id}");
        }
        assert_eq!(
            got,
            [
                json!({"mic_gain_db": 12}),
                json!({"modules": {"vad": {"enabled": true}}}),
                json!({"modules": {"live_transcript": {"enabled": false}}}),
                json!({"modules": {"refinement": {"enabled": true}}}),
            ]
        );
        for id in [
            "overlay:set:mic_gain_db=24",
            "overlay:set:mic_gain_db=-6",
            "overlay:set:mic_gain_db=6.0",
            "overlay:set:hotkey_ptt=F1",
            "overlay:set:engine_dir=C:\\x",
            "overlay:set:updater=true",
            "overlay:set:overlay=false",
            "overlay:set:vad=1",
            "overlay:set:vad",
            "overlay:set:modules.vad.enabled=true",
            "overlay:set:vad=true&mic_gain_db=24",
            "mic_gain_db=6",
            "settings",
            MOVE,
            "",
        ] {
            assert!(
                !pick(id, |p| panic!("{id} reached the settings: {p}")),
                "{id}"
            );
        }
    }
}
