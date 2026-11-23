//! Tauri wiring: tray, single instance, windows, commands. Starts to the
//! tray with no window. Commands are listed in docs/ARCHITECTURE.md.

use crate::core::audio::{self, AudioConfig, Capture, MicInfo};
use crate::core::dictation::Stats;
use crate::core::engine::{Engine, EngineInfo};
use crate::core::events::{Event, EventBus, FRONTEND_EVENT};
use crate::core::hotkey::{self, FieldError, HotkeyEvent, PluginHost};
use crate::core::pipeline::{Deps, Input, Pipeline, PipelineState};
use crate::core::settings::{Settings, SettingsStore};
use crate::core::{data_dir, logging, paste, platform, window, CoreHandles};
use crate::modules::{self, ModuleContext, ModuleInfo, ModuleTech, Registry, TrayItem};
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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
    logging::init(&data_dir.join("logs"), false);
    log::info!("Trispr Flow Lite {} starting", env!("CARGO_PKG_VERSION"));
    let app = tauri::Builder::default()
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
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            setup(app.handle(), data_dir.clone())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            update_settings,
            get_status,
            list_input_devices,
            list_input_devices_detailed,
            open_settings,
            module_call,
            probe_hotkey,
            pause_hotkeys,
            resume_hotkeys,
            mic_test_start,
            mic_test_stop,
            system_stats,
            engine_info,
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

fn setup(app: &AppHandle, data_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let settings = Arc::new(SettingsStore::load(data_dir.join("settings.json")));
    let bus = Arc::new(EventBus::default());
    let registry = Registry::new(modules::all());
    let engine = Engine::new(bus.clone(), data_dir.join("logs"));
    let capture = Capture::spawn(audio_config(&settings.get()));
    capture.set_gain_db(settings.get().mic_gain_db);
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

    let handle = app.clone();
    let errors = last_error.clone();
    bus.subscribe(move |e| {
        match e {
            Event::Error { stage, message } => {
                *errors.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some(format!("{stage}: {message}"))
            }
            Event::Pasted { .. } => *errors.lock().unwrap_or_else(|p| p.into_inner()) = None,
            _ => {}
        }
        let _ = handle.emit(FRONTEND_EVENT, e);
    });

    // Esc cancels a take; registered only while recording. The plugin waits
    // for the main thread, so this runs off the pipeline thread.
    let (handle, p) = (app.clone(), pipeline.clone());
    bus.subscribe(move |e| {
        if let Event::StateChanged { state } = e {
            let (handle, p, on) = (
                handle.clone(),
                p.clone(),
                *state == PipelineState::Recording,
            );
            let _ = std::thread::Builder::new()
                .name("esc".into())
                .spawn(move || hotkey::set_escape(&handle, on, move || p.cancel_take()));
        }
    });

    registry.start(ModuleContext {
        app: Some(app.clone()),
        settings: settings.clone(),
        bus: bus.clone(),
        data_dir: data_dir.clone(),
    });

    setup_tray(app, &bus, &registry, &last_error)?;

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
    let s = core.settings.get();
    apply_autostart(s.autostart);
    if let Err(e) = register_hotkeys(app, &core, &s, None) {
        core.bus.publish(Event::Error {
            stage: "hotkey".into(),
            message: e.message,
        });
    }
    let first_start = !s.first_run_done;
    app.manage(core);
    // First start: the settings window shows the first-run card.
    if first_start {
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

/// Register the pair from `s`; on failure `old` comes back (if given).
fn register_hotkeys(
    app: &AppHandle,
    core: &Arc<Core>,
    s: &Settings,
    old: Option<&Settings>,
) -> Result<(), FieldError> {
    let pipeline = core.pipeline.clone();
    let sink = move |e: HotkeyEvent| {
        let at_ms = pipeline.now_ms();
        pipeline.send(match e {
            HotkeyEvent::PttDown => Input::PttDown { at_ms },
            HotkeyEvent::PttUp => Input::PttUp { at_ms },
            HotkeyEvent::Toggle => Input::Toggle { at_ms },
        });
    };
    let host = PluginHost {
        app: app.clone(),
        sink,
    };
    let r = hotkey::register_pair(
        &host,
        (&s.hotkey_ptt, &s.hotkey_toggle),
        old.map(|o| (o.hotkey_ptt.as_str(), o.hotkey_toggle.as_str())),
    );
    match &r {
        Ok(()) => log::info!(
            "hotkeys: {} (hold), {} (toggle)",
            s.hotkey_ptt,
            s.hotkey_toggle
        ),
        Err(e) => log::warn!("hotkeys: {}", e.message),
    }
    r
}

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
    let menu = Menu::new(app)?;
    menu.append(status)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "settings",
        "Settings",
        true,
        None::<&str>,
    )?)?;
    for (module, spec) in registry.windows() {
        let id = format!("window:{module}");
        menu.append(&MenuItem::with_id(app, id, spec.title, true, None::<&str>)?)?;
    }
    let items = registry.tray_items();
    for (i, (_, item)) in items.iter().enumerate() {
        let id = format!("module:{i}");
        match item.checked {
            Some(on) => menu.append(&CheckMenuItem::with_id(
                app,
                id,
                &item.label,
                true,
                on,
                None::<&str>,
            )?)?,
            None => menu.append(&MenuItem::with_id(
                app,
                id,
                &item.label,
                true,
                None::<&str>,
            )?)?,
        }
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?)?;
    Ok((menu, items))
}

/// Tray icon per state (design/icons/final has idle, recording and a busy
/// variant; there is no error icon, an error shows in the tooltip and the
/// status line).
fn setup_tray(
    app: &AppHandle,
    bus: &Arc<EventBus>,
    registry: &Arc<Registry>,
    last_error: &Arc<Mutex<Option<String>>>,
) -> tauri::Result<()> {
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
            id if id.starts_with("window:") => {
                let (app, module) = (app.clone(), id["window:".len()..].to_string());
                // Not on the main thread: window creation waits for it.
                let _ = std::thread::Builder::new()
                    .name("tray-window".into())
                    .spawn(move || open_module(&app, &module));
            }
            id => {
                let picked = id
                    .strip_prefix("module:")
                    .and_then(|i| i.parse::<usize>().ok())
                    .and_then(|i| {
                        its.lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .get(i)
                            .cloned()
                    });
                if let Some((module, item)) = picked {
                    let reg = reg.clone();
                    // Module code never runs on the main thread.
                    let _ =
                        std::thread::Builder::new()
                            .name("tray-click".into())
                            .spawn(move || {
                                if let Err(e) = reg.command(module, &item.method, item.args.clone())
                                {
                                    log::warn!("tray: {module}.{}: {e}", item.method);
                                }
                                if let Some(ctx_bus) = reg.bus() {
                                    ctx_bus.publish(Event::TrayChanged);
                                }
                            });
                }
            }
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                open_settings_window(tray.app_handle());
            }
        })
        .build(app)?;
    let (handle, reg, errors) = (app.clone(), registry.clone(), last_error.clone());
    bus.subscribe(move |e| match e {
        Event::StateChanged { state } => {
            let _ = tray.set_icon(Some(tray_image(*state)));
            let label = serde_json::to_value(state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let _ = status.set_text(format!("Status: {label}"));
            let tip = match errors.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                Some(err) if *state == PipelineState::Idle => format!("Trispr Flow Lite: {err}"),
                _ => format!("Trispr Flow Lite: {label}"),
            };
            let _ = tray.set_tooltip(Some(tip));
        }
        Event::Error { stage, message } => {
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
            let _ = std::thread::Builder::new()
                .name("tray-menu".into())
                .spawn(move || match build_menu(&handle, &status, &reg) {
                    Ok((menu, new_items)) => {
                        *items.lock().unwrap_or_else(|p| p.into_inner()) = new_items;
                        let _ = tray.set_menu(Some(menu));
                    }
                    Err(e) => log::warn!("tray: menu not rebuilt: {e}"),
                });
        }
        _ => {}
    });
    Ok(())
}

pub fn open_settings_window(app: &AppHandle) {
    let Some(w) = window::open(
        app,
        "settings",
        "settings/index.html",
        "Trispr Flow Lite",
        (880.0, 640.0),
        (720.0, 480.0),
    ) else {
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
    let Some((_, spec)) = core
        .registry
        .windows()
        .into_iter()
        .find(|(name, _)| *name == module)
    else {
        return false;
    };
    let (label, url) = window::module_window(module);
    let size = (spec.width, spec.height);
    window::open(app, &label, &url, spec.title, size, (480.0, 400.0));
    true
}

fn resume(app: &AppHandle, core: &Arc<Core>) {
    if core.hotkeys_paused.swap(false, Ordering::AcqRel) {
        let s = core.settings.get();
        if let Err(e) = register_hotkeys(app, core, &s, None) {
            core.bus.publish(Event::Error {
                stage: "hotkey".into(),
                message: e.message,
            });
        }
    }
}

// ------------------------------------------------------------------- commands

#[derive(Serialize)]
struct Status {
    version: &'static str,
    state: PipelineState,
    engine_running: bool,
    last_error: Option<String>,
    data_dir: String,
    modules: Vec<ModuleInfo>,
    microphone: MicInfo,
    hotkeys_paused: bool,
    /// Counters and running averages of this run (also in `dictation_done`).
    stats: Stats,
}

#[derive(Serialize)]
struct EngineReport {
    whisper: EngineInfo,
    /// Technical facts of enabled modules (`Module::info`).
    modules: Vec<ModuleTech>,
}

#[derive(Serialize)]
struct InputDevice {
    name: String,
    is_default: bool,
}

#[tauri::command]
fn get_settings(core: State<'_, Arc<Core>>) -> Settings {
    core.settings.get()
}

/// Strict merge patch. A hotkey that cannot be registered is refused and the
/// old pair stays active; errors are `{ field, message }`.
#[tauri::command]
async fn update_settings(
    app: AppHandle,
    core: State<'_, Arc<Core>>,
    patch: Value,
) -> Result<Settings, FieldError> {
    let core = core.inner().clone();
    let _serial = core.settings.write_lock();
    let before = core.settings.get();
    let after = core
        .settings
        .preview(&patch)
        .map_err(|m| FieldError::new(None, m))?;
    hotkey::validate(&after.hotkey_ptt, &after.hotkey_toggle)?;
    after.check_modules().map_err(|field| {
        FieldError::new(Some(&field), "This must be on or off (true or false).")
    })?;
    // A changed engine folder or model file must exist; modules check theirs.
    crate::core::paths::check_settings(&before, &after)
        .map_err(|(field, m)| FieldError::new(Some(field), m))?;
    core.registry
        .check_settings(&before, &after)
        .map_err(|(field, m)| FieldError::new(Some(&field), m))?;
    let hotkeys_changed =
        (&before.hotkey_ptt, &before.hotkey_toggle) != (&after.hotkey_ptt, &after.hotkey_toggle);
    let paused = core.hotkeys_paused.load(Ordering::Acquire);
    if hotkeys_changed && !paused {
        register_hotkeys(&app, &core, &after, Some(&before))?;
    }
    if let Err(m) = core.settings.commit(after.clone()) {
        if hotkeys_changed && !paused {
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
    if core.engine.paths(&before) != core.engine.paths(&after) {
        core.engine.stop();
    }
    // The write lock only serialises writers of the file. A module may write
    // its own settings in `init` (`SettingsStore::update` takes the same
    // lock), so it is released before the modules are switched;
    // `Registry::sync` serialises itself.
    drop(_serial);
    core.registry.sync();
    core.bus.publish(Event::SettingsChanged);
    Ok(after)
}

#[tauri::command]
fn get_status(core: State<'_, Arc<Core>>) -> Status {
    Status {
        version: env!("CARGO_PKG_VERSION"),
        state: core.pipeline.state(),
        engine_running: core.engine.is_running(),
        last_error: core
            .last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
        data_dir: crate::core::paths::normalize(&core.data_dir)
            .display()
            .to_string(),
        modules: core.registry.infos(),
        microphone: core.capture.mic_info(),
        hotkeys_paused: core.hotkeys_paused.load(Ordering::Acquire),
        stats: core.pipeline.stats(),
    }
}

/// Video memory and RAM, read now. Only on request: nothing here repeats.
#[tauri::command]
async fn system_stats() -> platform::SystemStats {
    platform::system_stats()
}

/// Speech engine and module technology (versions, backend, models).
#[tauri::command]
async fn engine_info(core: State<'_, Arc<Core>>) -> Result<EngineReport, String> {
    let mut whisper = core.engine.info(&core.settings.get());
    let mut modules = core.registry.tech_info();
    // A module that knows the version answers with the reserved label.
    if let Some(v) = modules::take_item(&mut modules, modules::WHISPER_VERSION) {
        whisper.version = v;
    }
    Ok(EngineReport { whisper, modules })
}

/// Show an existing folder in Explorer; files are never opened or run.
#[tauri::command]
async fn open_path(path: String) -> Result<(), String> {
    platform::open_folder(std::path::Path::new(&path))
}

/// Open (or focus) the window of an enabled module.
#[tauri::command]
async fn open_module_window(app: AppHandle, module: String) -> Result<(), String> {
    if open_module(&app, &module) {
        Ok(())
    } else {
        Err(format!(
            "module '{module}' has no window or is switched off"
        ))
    }
}

#[tauri::command]
async fn list_input_devices() -> Vec<String> {
    audio::input_device_names()
}

/// Like `list_input_devices`, with the Windows default marked.
#[tauri::command]
async fn list_input_devices_detailed() -> Vec<InputDevice> {
    let default = audio::default_input_device_name();
    audio::input_device_names()
        .into_iter()
        .map(|name| InputDevice {
            is_default: Some(&name) == default.as_ref(),
            name,
        })
        .collect()
}

/// Async: creating a window from a sync command deadlocks on Windows.
#[tauri::command]
async fn open_settings(app: AppHandle) {
    open_settings_window(&app);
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

/// True when `combo` is free (or already ours). Takes nothing over.
#[tauri::command]
async fn probe_hotkey(app: AppHandle, combo: String) -> Result<bool, String> {
    hotkey::probe(&app, &combo)
}

/// While the settings window records a new combination. Closing the window
/// resumes automatically.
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

/// Microphone test while the settings window is open: `level` events
/// without a take, 20 per second. Ends with the window at the latest.
fn mic_test(core: &Arc<Core>, on: bool) {
    let was = core.capture.metering();
    core.capture.meter(on);
    if on && !was {
        let (capture, bus, pipeline) = (
            core.capture.clone(),
            core.bus.clone(),
            core.pipeline.clone(),
        );
        let _ = std::thread::Builder::new()
            .name("mic-test".into())
            .spawn(move || {
                while capture.metering() {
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

#[tauri::command]
async fn resume_hotkeys(app: AppHandle, core: State<'_, Arc<Core>>) -> Result<(), String> {
    resume(&app, core.inner());
    Ok(())
}
