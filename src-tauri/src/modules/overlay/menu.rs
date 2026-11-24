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

/// Shows `menu` at `at` and blocks until it closes. The right-click went to the WebView2 process, so muda's
/// attempt to make the overlay the foreground window may be refused: `platform::popup_menu` copes.
#[cfg(windows)]
pub fn show(window: &WebviewWindow, menu: &Menu<Wry>, at: LogicalPosition<f64>) {
    let own = window.hwnd().map_or(0, |h| h.0 as isize);
    let on_main = |f: fn()| drop(window.run_on_main_thread(f));
    let (before, after, restored) = crate::core::platform::popup_menu(own, on_main, || {
        let _ = window.popup_menu_at(menu, at);
    });
    log::info!("overlay: menu closed; foreground before {before:#x} after {after:#x} overlay {own:#x} given back {restored}");
}

#[cfg(not(windows))]
pub fn show(window: &WebviewWindow, menu: &Menu<Wry>, at: LogicalPosition<f64>) {
    let _ = window.popup_menu_at(menu, at);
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
