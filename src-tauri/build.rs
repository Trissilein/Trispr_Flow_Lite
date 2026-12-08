// Every app command is listed here: only a window whose capability names the
// command's `allow-<name>` permission may call it (capabilities/*.json). A new
// command that is not listed and granted is refused to every window.
const COMMANDS: &[&str] = &[
    "get_settings",
    "update_settings",
    "get_status",
    "list_input_devices_detailed",
    "module_call",
    "probe_hotkey",
    "pause_hotkeys",
    "resume_hotkeys",
    "mic_test_start",
    "mic_test_stop",
    "system_stats",
    "free_memory",
    "engine_info",
    "export_settings",
    "import_settings",
    "open_path",
    "open_module_window",
];

fn main() {
    let app = tauri_build::AppManifest::new().commands(COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(app))
        .expect("tauri build failed");
}
