//! Tauri wiring: tray, single instance, windows, commands. Starts to the
//! tray with no window. Commands are listed in docs/ARCHITECTURE.md.

use crate::core::audio::{self, AudioConfig, Capture};
use crate::core::engine::Engine;
use crate::core::events::{EngineStatus, Event, EventBus, FRONTEND_EVENT};
use crate::core::hotkey::{self, FieldError, PluginHost};
use crate::core::pending::PendingPaste;
use crate::core::pipeline::{Deps, Pipeline, PipelineState};
use crate::core::settings::{Settings, SettingsStore};
use crate::core::{
    data_dir, guard, logging, paste, paths, platform, settings, spawn, window, CoreHandles, Lock,
    DEV_DIR, DIR,
};
use crate::modules::{self, ModuleContext, Registry, TrayItem};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};

pub struct Core {
    settings: Arc<SettingsStore>,
    bus: Arc<EventBus>,
    engine: Arc<Engine>,
    capture: Arc<Capture>,
    pipeline: Arc<Pipeline>,
    registry: Arc<Registry>,
    last_error: Arc<Mutex<Option<String>>>,
    hotkeys_paused: AtomicBool,
    data_dir: PathBuf,
}

pub fn audio_config(s: &Settings) -> AudioConfig {
    AudioConfig {
        mode: s.mic_mode,
        device: s.input_device.clone(),
        preroll_ms: s.preroll_ms,
    }
}

pub fn run() {
    let data_dir = data_dir();
    // First start of a developer build: copy from the installed app's folder. Before the log opens (it makes the folder).
    let seeded = if data_dir.file_name().is_some_and(|n| n == DEV_DIR) {
        guard::seed_dev(&data_dir.with_file_name(DIR), &data_dir)
    } else {
        vec![]
    };
    logging::init(&data_dir.join("logs"));
    seeded.iter().for_each(|l| log::info!("{l}"));
    log::info!("Trispr Flow Lite {} starting", env!("CARGO_PKG_VERSION"));
    let builder = tauri::Builder::default()
        // A second start opens settings; `--quit` ends the running app cleanly.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.iter().any(|a| a == "--quit") {
                app.exit(0);
            } else {
                open_settings_window(app);
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        // Folder and file pickers; capability `dialog.json` allows only `open`.
        .plugin(tauri_plugin_dialog::init());
    // The app's own update: used by the updater module only; no window may call its commands.
    #[cfg(feature = "updater")]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    let app = builder
        .setup(move |app| Ok(setup(app.handle(), data_dir.clone())?))
        .invoke_handler(tauri::generate_handler![
            get_settings,
            update_settings,
            get_status,
            list_input_devices_detailed,
            module_call,
            probe_hotkey,
            pause_hotkeys,
            resume_hotkeys,
            mic_test_start,
            mic_test_stop,
            system_stats,
            free_memory,
            engine_info,
            export_settings,
            import_settings,
            open_path,
            open_module_window
        ])
        .build(tauri::generate_context!())
        .expect("cannot build the app");
    app.run(|app, event| match event {
        // Closing the last window must not end a tray app; Quit passes a code.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        RunEvent::Exit => {
            if let Some(core) = app.try_state::<Arc<Core>>() {
                core.registry.shutdown_all();
                core.engine.stop();
            }
            log::info!("exit");
        }
        _ => {}
    });
}

fn setup(app: &AppHandle, data_dir: PathBuf) -> tauri::Result<()> {
    // Before anything below reads or rewrites the files: a copy outside the data folder (`core::guard`), and the
    // lock that tells `--setup` this app runs.
    guard::backup_now(&data_dir);
    if !guard::hold(&data_dir) {
        log::warn!("data lock: another process holds {}", data_dir.display());
    }
    let settings = Arc::new(SettingsStore::load(data_dir.join("settings.json")));
    let s = settings.get();
    let bus = Arc::new(EventBus::default());
    let registry = Registry::new(modules::all());
    let engine = Engine::new(bus.clone(), data_dir.join("logs"));
    let capture = Capture::spawn(audio_config(&s));
    capture.set_gain_db(s.mic_gain_db);
    let pipeline = Pipeline::spawn(Deps {
        capture: capture.clone(),
        engine: engine.clone(),
        settings: settings.clone(),
        bus: bus.clone(),
        stages: registry.clone(),
        paste: Arc::new(paste::paste),
    });
    bus.attach(CoreHandles {
        pipeline: pipeline.clone(),
        engine: engine.clone(),
        capture: capture.clone(),
    });
    let last_error = Arc::new(Mutex::new(None));
    let pending = PendingPaste::new(bus.clone());
    let (handle, errors, p) = (app.clone(), last_error.clone(), pipeline.clone());
    let (pend, settings_now, eng) = (pending.clone(), settings.clone(), engine.clone());
    bus.subscribe(move |e| {
        match e {
            // The engine's files may have changed (a setting, a download that finished): check them again; the
            // check starts nothing when the paths are the ones already started.
            Event::SettingsChanged | Event::TrayChanged => {
                eng.check_ready_async(settings_now.get())
            }
            Event::Error { stage, message } => {
                *errors.locked() = Some(format!("{stage}: {message}"))
            }
            Event::Pasted { .. } => {
                *errors.locked() = None;
                // Pasted by the hotkey meanwhile: nothing left to wait for.
                pend.cancel("replaced");
            }
            // No text field: stage 2 keeps the text for the next one, when the user asked for it.
            Event::PasteHeld { .. } if settings_now.get().paste_on_focus => {
                let wait = Duration::from_secs(settings_now.get().paste_wait_s.into());
                p.last_text()
                    .into_iter()
                    .for_each(|text| pend.arm(text, wait));
            }
            // Esc cancels a take or a waiting paste; registered only then. The plugin
            // waits for the main thread, so this runs off the pipeline thread.
            Event::StateChanged { .. }
            | Event::PendingPaste { .. }
            | Event::PendingEnded { .. } => {
                // A new take replaces a waiting text; it must not land in the next field after it.
                if matches!(
                    e,
                    Event::StateChanged {
                        state: PipelineState::Recording
                    }
                ) {
                    pend.cancel("replaced");
                }
                // The push-to-talk release hook lives only while a take records.
                if let Event::StateChanged { state } = e {
                    hotkey::sync_ptt_hook(*state);
                }
                let esc = hotkey::PluginEscape(handle.clone(), p.clone(), pend.clone());
                let _ = spawn("esc", move || hotkey::sync_escape(&esc));
            }
            _ => {}
        }
        let _ = handle.emit(FRONTEND_EVENT, e);
    });
    registry.start(ModuleContext {
        app: Some(app.clone()),
        settings: settings.clone(),
        bus: bus.clone(),
        data_dir: data_dir.clone(),
    });
    setup_tray(
        app,
        &bus,
        &registry,
        &last_error,
        (&pipeline, &pending, &settings),
    )?;
    let core = Arc::new(Core {
        settings,
        bus,
        engine,
        capture,
        pipeline,
        registry,
        last_error,
        hotkeys_paused: AtomicBool::new(false),
        data_dir,
    });
    apply_autostart(s.autostart);
    register_or_report(app, &core);
    // First start, or setup still incomplete: the settings window opens on the first-run or Setup card.
    let setup = core.engine.missing(&s).is_some();
    // Once at start: the files, and a first start of the server so the first take does not wait for it.
    core.engine.check_ready_async(s.clone());
    app.manage(core);
    if !s.first_run_done || setup {
        open_settings_window(app);
    }
    log::info!("ready");
    Ok(())
}

/// Bring the per-user Run entry in line with the setting (and this exe's path).
fn apply_autostart(want: bool) {
    use crate::core::platform::{autostart_get, autostart_plan, autostart_set, Autostart};
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let r = match autostart_plan(want, autostart_get().as_deref(), &exe.display().to_string()) {
        Autostart::Keep => Ok(()),
        Autostart::Write(cmd) => autostart_set(Some(&cmd)),
        Autostart::Delete => autostart_set(None),
    };
    if let Err(e) = r {
        log::warn!("{e}");
    }
}

/// Register the hotkeys from `s`; on failure `old` comes back (if given).
fn register_hotkeys(
    app: &AppHandle,
    core: &Core,
    s: &Settings,
    old: Option<&Settings>,
) -> Result<(), FieldError> {
    let r = hotkey::register_all(&PluginHost(app.clone(), core.pipeline.clone()), s, old);
    match &r {
        Ok(()) => log::info!(
            "hotkeys: {} (hold), {} (toggle), {} (paste last)",
            s.hotkey_ptt,
            s.hotkey_toggle,
            s.hotkey_paste_last
        ),
        Err(e) => log::warn!("hotkeys: {}", e.message),
    }
    r
}

/// The settings' hotkeys; a failure becomes an `error` event.
fn register_or_report(app: &AppHandle, core: &Core) {
    if let Err(e) = register_hotkeys(app, core, &core.settings.get(), None) {
        core.bus.publish(Event::Error {
            stage: "hotkey".into(),
            message: e.message,
        });
    }
}

/// Idle, recording and a busy icon; an error shows in the tooltip and the status line.
fn tray_image(state: PipelineState) -> Image<'static> {
    let bytes: &'static [u8] = match state {
        PipelineState::Idle => include_bytes!("../../design/icons/final/tray-idle.png"),
        PipelineState::Recording => include_bytes!("../../design/icons/final/tray-recording.png"),
        _ => include_bytes!("../../design/icons/final/tray-refining.png"),
    };
    Image::from_bytes(bytes).expect("embedded tray icon")
}

/// Module tray entries with the module each belongs to.
type TrayEntries = Vec<(&'static str, TrayItem)>;

/// Status, Settings, module windows (`window:<module>`), the entries enabled
/// modules add (`module:<index>`; `items` keeps what they call), Quit.
fn build_menu(
    app: &AppHandle,
    status: &MenuItem<tauri::Wry>,
    registry: &Registry,
) -> tauri::Result<(Menu<tauri::Wry>, TrayEntries)> {
    let item = |id: String, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
    let menu = Menu::new(app)?;
    menu.append(status)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&item("settings".into(), "Settings")?)?;
    for (module, spec) in registry.windows() {
        menu.append(&item(format!("window:{module}"), spec.title)?)?;
    }
    // Waits for the next text field (the hotkey pastes at once); works with "Paste when a text field gets focus" off.
    menu.append(&item("paste-last".into(), "Paste last dictation")?)?;
    let items = registry.tray_items();
    for (i, (_, it)) in items.iter().enumerate() {
        let id = format!("module:{i}");
        match it.checked {
            Some(on) => menu.append(&CheckMenuItem::with_id(
                app,
                id,
                &it.label,
                true,
                on,
                None::<&str>,
            )?)?,
            None => menu.append(&item(id, &it.label)?)?,
        }
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&item("quit".into(), "Quit")?)?;
    Ok((menu, items))
}

fn setup_tray(
    app: &AppHandle,
    bus: &Arc<EventBus>,
    registry: &Arc<Registry>,
    last_error: &Arc<Mutex<Option<String>>>,
    (pipeline, pending, settings): (&Arc<Pipeline>, &Arc<PendingPaste>, &Arc<SettingsStore>),
) -> tauri::Result<()> {
    let (pipeline, pending, settings) = (pipeline.clone(), pending.clone(), settings.clone());
    let live = pipeline.clone();
    let status = MenuItem::with_id(app, "status", "Status: idle", false, None::<&str>)?;
    let (menu, items) = build_menu(app, &status, registry)?;
    let items = Arc::new(Mutex::new(items));
    let (reg, its) = (registry.clone(), items.clone());
    let tray = TrayIconBuilder::with_id("main")
        .icon(tray_image(PipelineState::Idle))
        .tooltip("Trispr Flow Lite: idle")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, e| match e.id().as_ref() {
            "settings" => open_settings_window(app),
            "quit" => app.exit(0),
            "paste-last" => {
                let (pipeline, pending, settings) = (pipeline.clone(), pending.clone(), settings.clone());
                let _ = spawn("tray-paste-last", move || {
                    let wait = Duration::from_secs(settings.get().paste_wait_s.into());
                    pipeline.last_text().into_iter().for_each(|t| pending.arm(t, wait));
                });
            }
            id if id.starts_with("window:") => {
                let (app, module) = (app.clone(), id["window:".len()..].to_string());
                // Not on the main thread: window creation waits for it.
                let _ = spawn("tray-window", move || {
                    open_module(&app, &module);
                });
            }
            id => {
                let picked = id
                    .strip_prefix("module:")
                    .and_then(|i| i.parse::<usize>().ok())
                    .and_then(|i| its.locked().get(i).cloned());
                let Some((module, item)) = picked else { return };
                let reg = reg.clone();
                // Module code never runs on the main thread.
                let _ = spawn("tray-click", move || {
                    if let Err(e) = reg.command(module, &item.method, item.args.clone()) {
                        log::warn!("tray: {module}.{}: {e}", item.method);
                    }
                    if let Some(bus) = reg.bus() {
                        bus.publish(Event::TrayChanged);
                    }
                });
            }
        })
        .on_tray_icon_event(|tray, e| match e {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => open_settings_window(tray.app_handle()),
            #[cfg(windows)]
            TrayIconEvent::Click {
                button: MouseButton::Right,
                button_state: MouseButtonState::Up,
                ..
            } => drop(tray.with_inner_tray_icon(|t| {
                let (own, on_main) = (t.window_handle() as isize, |f: fn()| f());
                let (before, after, back) = platform::popup_menu(own, on_main, || t.show_menu());
                log::info!("tray: menu closed; foreground before {before:#x} after {after:#x} given back {back}");
            })),
            _ => {}
        })
        .build(app)?;
    // tray-icon opens the menu inside its click handler with the bottom at the cursor, inside the taskbar,
    // which Explorer may raise over it. Opened from the event loop instead, at the icon's top edge.
    #[cfg(windows)]
    let _ = tray.with_inner_tray_icon(|t| t.set_show_menu_on_right_click(false));
    let (handle, reg, errors) = (app.clone(), registry.clone(), last_error.clone());
    // While the speech engine is missing every take is refused: "setup needed" replaces "idle" in the text and the
    // tooltip (no icon of its own: the idle icon stays).
    let missing = Arc::new(AtomicBool::new(false));
    let show = {
        let (tray, status, errors, missing) = (
            tray.clone(),
            status.clone(),
            errors.clone(),
            missing.clone(),
        );
        move |state: PipelineState| {
            let label = serde_json::to_value(state).unwrap_or_default();
            let label = label.as_str().unwrap_or_default().to_string();
            let idle = state == PipelineState::Idle;
            let (text, tip) = if idle && missing.load(Ordering::Acquire) {
                (
                    "Status: setup needed".to_string(),
                    "Trispr Flow Lite: setup needed, speech engine missing".to_string(),
                )
            } else {
                let tip = match errors.locked().as_ref() {
                    Some(err) if idle => format!("Trispr Flow Lite: {err}"),
                    _ => format!("Trispr Flow Lite: {label}"),
                };
                (format!("Status: {label}"), tip)
            };
            let _ = status.set_text(text);
            let _ = tray.set_tooltip(Some(tip));
        }
    };
    bus.subscribe(move |e| match e {
        Event::StateChanged { state } => {
            let _ = tray.set_icon(Some(tray_image(*state)));
            show(*state);
        }
        Event::EngineStatus { status, .. } => {
            missing.store(*status == EngineStatus::Missing, Ordering::Release);
            show(live.state());
        }
        Event::Error { stage, message } => {
            if message == crate::core::pipeline::ENGINE_MISSING {
                missing.store(true, Ordering::Release);
            }
            let _ = status.set_text(format!("Status: {stage} error, see settings"));
            let _ = tray.set_tooltip(Some(format!("Trispr Flow Lite: {stage} error: {message}")));
        }
        Event::SettingsChanged | Event::TrayChanged => {
            let (handle, reg, tray, status, items) = (
                handle.clone(),
                reg.clone(),
                tray.clone(),
                status.clone(),
                items.clone(),
            );
            // Module `tray_items` run off the publishing thread.
            let _ = spawn("tray-menu", move || {
                match build_menu(&handle, &status, &reg) {
                    Ok((menu, new_items)) => {
                        *items.locked() = new_items;
                        let _ = tray.set_menu(Some(menu));
                    }
                    Err(e) => log::warn!("tray: menu not rebuilt: {e}"),
                }
            });
        }
        _ => {}
    });
    Ok(())
}

pub fn open_settings_window(app: &AppHandle) {
    open_settings_at(app, "");
}

/// Open the settings on `section` (a section id, "" = the first one): in the URL of a new window, as the
/// `tfl:goto` event to an open one. The page shows Setup instead while setup is incomplete.
pub fn open_settings_at(app: &AppHandle, section: &str) {
    let size = ((880.0, 640.0), (720.0, 480.0));
    let url = format!("settings/index.html#{section}");
    let Some(w) = window::open(app, "settings", &url, "Trispr Flow Lite", size) else {
        let _ = app.emit_to("settings", "tfl:goto", section);
        return;
    };
    // Hotkeys paused for recording a new combination come back on close.
    let handle = app.clone();
    w.on_window_event(move |e| {
        if matches!(e, WindowEvent::Destroyed) {
            if let Some(core) = handle.try_state::<Arc<Core>>() {
                resume(&handle, &core);
                mic_test(&core, false);
            }
        }
    });
}

/// The window of an enabled module (`Module::window`).
fn open_module(app: &AppHandle, module: &str) -> bool {
    let Some(core) = app.try_state::<Arc<Core>>() else {
        return false;
    };
    let windows = core.registry.windows();
    let Some((_, spec)) = windows.iter().find(|(name, _)| *name == module) else {
        return false;
    };
    let (label, url) = window::module_window(module);
    let size = ((spec.width, spec.height), (480.0, 400.0));
    window::open(app, &label, &url, spec.title, size);
    true
}

fn resume(app: &AppHandle, core: &Core) {
    if core.hotkeys_paused.swap(false, Ordering::AcqRel) {
        register_or_report(app, core);
    }
}

// ------------------------------------------------------------------- commands

#[tauri::command]
fn get_settings(core: State<'_, Arc<Core>>) -> Settings {
    core.settings.get()
}

/// Strict merge patch. A hotkey that cannot be registered is refused and the
/// old pair stays active; errors are `{ field, message }`.
#[tauri::command]
pub(crate) async fn update_settings(
    app: AppHandle,
    core: State<'_, Arc<Core>>,
    patch: Value,
) -> Result<Settings, FieldError> {
    let core = core.inner().clone();
    let serial = core.settings.write_lock();
    let before = core.settings.get();
    let field = |f: &str, m: String| FieldError::new(Some(f), m);
    let after = core
        .settings
        .preview(&patch)
        .map_err(|m| FieldError::new(None, m))?;
    hotkey::validate(&after)?;
    after
        .check_modules()
        .map_err(|f| field(&f, "This must be on or off (true or false).".into()))?;
    // A changed engine folder or model file must exist; modules check theirs.
    paths::check_settings(&before, &after).map_err(|(f, m)| field(f, m))?;
    core.registry
        .check_settings(&before, &after)
        .map_err(|(f, m)| field(&f, m))?;
    let keys = |s: &Settings| {
        (
            s.hotkey_ptt.clone(),
            s.hotkey_toggle.clone(),
            s.hotkey_paste_last.clone(),
        )
    };
    let rehook = keys(&before) != keys(&after) && !core.hotkeys_paused.load(Ordering::Acquire);
    if rehook {
        register_hotkeys(&app, &core, &after, Some(&before))?;
    }
    if let Err(m) = core.settings.commit(after.clone()) {
        if rehook {
            let _ = register_hotkeys(&app, &core, &before, None);
        }
        return Err(FieldError::new(
            None,
            format!("Settings could not be saved: {m}"),
        ));
    }
    if audio_config(&before) != audio_config(&after) {
        core.capture.configure(audio_config(&after));
    }
    core.capture.set_gain_db(after.mic_gain_db);
    if before.autostart != after.autostart {
        apply_autostart(after.autostart);
    }
    core.engine.set_idle_timeout(after.engine_idle_timeout_s);
    if core.engine.paths(&before) != core.engine.paths(&after) {
        core.engine.stop();
    }
    // Released before the modules are switched: a module may write its own
    // settings in `init` (same lock); `Registry::sync` serialises itself.
    drop(serial);
    core.registry.sync();
    core.bus.publish(Event::SettingsChanged);
    Ok(after)
}

#[tauri::command]
fn get_status(core: State<'_, Arc<Core>>) -> Value {
    let bak = guard::backup_dir(&core.data_dir);
    json!({
        "version": env!("CARGO_PKG_VERSION"), "state": core.pipeline.state(),
        "engine_running": core.engine.is_running(), "last_error": *core.last_error.locked(),
        // `status`: ready, missing, failed; null until the first check has finished.
        "engine": core.engine.status().map(|(status, message)| json!({ "status": status, "message": message })),
        "data_dir": paths::normalize(&core.data_dir).display().to_string(),
        "backups": { "dir": paths::normalize(&bak).display().to_string(), "count": guard::backups(&bak).len() },
        "modules": core.registry.infos(),
        "microphone": core.capture.mic_info(), "stats": core.pipeline.stats(),
        "last": core.pipeline.last(),
        "hotkeys_paused": core.hotkeys_paused.load(Ordering::Acquire),
    })
}

/// Video memory and RAM, read now. Only on request: nothing here repeats.
#[tauri::command]
async fn system_stats() -> platform::SystemStats {
    platform::system_stats()
}

/// "Free memory": stop the speech engine and the modules' runtimes
/// (`Module::free_memory`), so their graphics memory is free; the next
/// dictation starts them again. Refused while a dictation runs.
pub fn free_memory_now(
    state: PipelineState,
    engine: &Engine,
    registry: &Registry,
) -> Result<(), String> {
    if state != PipelineState::Idle {
        return Err("Memory can be freed only while no dictation runs.".into());
    }
    // ponytail: no lock against a take that starts in this very moment; it
    // restarts what it needs, as after the idle stop.
    // Modules first: `engine.stop()` publishes, and what the settings window
    // reads then must already show their runtimes stopped.
    registry.free_memory();
    engine.stop();
    log::info!("memory: speech engine and module runtimes stopped on request");
    Ok(())
}

/// `free_memory_now`, then the same figures as `system_stats`.
#[tauri::command]
async fn free_memory(core: State<'_, Arc<Core>>) -> Result<platform::SystemStats, String> {
    free_memory_now(core.pipeline.state(), &core.engine, &core.registry)?;
    Ok(platform::system_stats())
}

#[tauri::command]
async fn engine_info(core: State<'_, Arc<Core>>) -> Result<Value, String> {
    let mut whisper = core.engine.info(&core.settings.get());
    let mut modules = core.registry.tech_info();
    if let Some(v) = modules::take_item(&mut modules, modules::WHISPER_VERSION) {
        whisper.version = v;
    }
    Ok(json!({ "whisper": whisper, "modules": modules }))
}

/// "Export settings": the whole settings file (vocabulary included) as a new file in `dir`; the path of the file.
#[tauri::command]
async fn export_settings(core: State<'_, Arc<Core>>, dir: String) -> Result<String, String> {
    if paths::is_network(&dir) {
        return Err(paths::NETWORK_REFUSED.into());
    }
    let file = settings::export_to(&core.settings.get(), std::path::Path::new(&dir))?;
    log::info!("settings exported to {}", file.display());
    Ok(file.display().to_string())
}

/// "Import settings": `commit` false reads and checks the file and says what is in it; true then applies it like
/// `update_settings` (hotkeys, folders and modules are checked the same way; one error and nothing changes).
#[tauri::command]
async fn import_settings(
    app: AppHandle,
    core: State<'_, Arc<Core>>,
    path: String,
    commit: bool,
) -> Result<Value, FieldError> {
    if paths::is_network(&path) {
        return Err(FieldError::new(None, paths::NETWORK_REFUSED));
    }
    let (patch, _, summary, skipped) =
        settings::read_export(std::path::Path::new(&path)).map_err(|m| FieldError::new(None, m))?;
    if commit {
        update_settings(app, core, patch).await?;
        log::info!(
            "settings imported from {path} ({summary}; {skipped} paths of another PC left out)"
        );
    }
    Ok(json!({ "summary": summary, "skipped": skipped, "committed": commit }))
}

/// Show an existing folder in Explorer; files are never opened or run.
#[tauri::command]
async fn open_path(path: String) -> Result<(), String> {
    platform::open_folder(std::path::Path::new(&path))
}

#[tauri::command]
async fn open_module_window(app: AppHandle, module: String) -> Result<(), String> {
    open_module(&app, &module)
        .then_some(())
        .ok_or_else(|| format!("module '{module}' has no window or is switched off"))
}

#[tauri::command]
async fn list_input_devices_detailed() -> Vec<Value> {
    let default = audio::default_input_device_name();
    let mark =
        |name: String| json!({ "is_default": Some(&name) == default.as_ref(), "name": name });
    audio::input_device_names().into_iter().map(mark).collect()
}

#[tauri::command]
async fn module_call(
    core: State<'_, Arc<Core>>,
    module: String,
    method: String,
    args: Value,
) -> Result<Value, String> {
    core.registry.command(&module, &method, args)
}

#[tauri::command]
async fn probe_hotkey(app: AppHandle, combo: String) -> Result<bool, String> {
    hotkey::probe(&app, &combo)
}

/// While the settings window records a new combination; closing it resumes.
#[tauri::command]
async fn pause_hotkeys(app: AppHandle, core: State<'_, Arc<Core>>) -> Result<(), String> {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    if !core.hotkeys_paused.swap(true, Ordering::AcqRel) {
        app.global_shortcut().unregister_all().map_err(|e| {
            log::warn!("hotkeys: pause failed: {e}");
            "The hotkeys could not be paused. Close the settings window and try again.".to_string()
        })?;
        log::info!("hotkeys: paused");
    }
    Ok(())
}

#[tauri::command]
async fn resume_hotkeys(app: AppHandle, core: State<'_, Arc<Core>>) -> Result<(), String> {
    resume(&app, core.inner());
    Ok(())
}

/// Microphone test while the settings window is open: `level` events
/// without a take, 20 per second. Ends with the window at the latest.
fn mic_test(core: &Core, on: bool) {
    // Each call has its own number: a loop of an earlier call ends at once.
    let n = core.capture.meter(on);
    if on {
        let (capture, bus, pipeline) = (
            core.capture.clone(),
            core.bus.clone(),
            core.pipeline.clone(),
        );
        let _ = spawn("mic-test", move || {
            while capture.metering(n) {
                // While recording the pipeline sends the level itself.
                if pipeline.state() != PipelineState::Recording {
                    bus.publish(Event::Level {
                        rms: capture.level(),
                    });
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
    }
}

#[tauri::command]
async fn mic_test_start(core: State<'_, Arc<Core>>) -> Result<(), String> {
    mic_test(core.inner(), true);
    Ok(())
}

#[tauri::command]
async fn mic_test_stop(core: State<'_, Arc<Core>>) -> Result<(), String> {
    mic_test(core.inner(), false);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_memory_is_refused_during_a_dictation() {
        let engine = Engine::new(Arc::new(EventBus::default()), std::env::temp_dir());
        let registry = Registry::new(Vec::new());
        use PipelineState as S;
        for s in [S::Recording, S::Transcribing, S::Refining, S::Pasting] {
            let e = free_memory_now(s, &engine, &registry).unwrap_err();
            assert_eq!(e, "Memory can be freed only while no dictation runs.");
        }
        assert_eq!(free_memory_now(S::Idle, &engine, &registry), Ok(()));
        assert!(!engine.is_running());
    }
}
