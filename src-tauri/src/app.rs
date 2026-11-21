//! Tauri wiring: tray, single instance, windows, commands. Starts to the
//! tray with no window. Commands are listed in docs/ARCHITECTURE.md.

use crate::core::audio::{self, AudioConfig, Capture};
use crate::core::engine::{self, Engine};
use crate::core::events::{Event, EventBus, FRONTEND_EVENT};
use crate::core::hotkey::{self, HotkeyEvent};
use crate::core::pipeline::{Deps, Input, Pipeline, PipelineState};
use crate::core::settings::{Settings, SettingsStore};
use crate::core::{data_dir, logging};
use crate::modules::{self, ModuleContext, ModuleInfo, Registry};
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};

pub struct Core {
    settings: Arc<SettingsStore>,
    bus: Arc<EventBus>,
    engine: Arc<Engine>,
    capture: Arc<Capture>,
    pipeline: Arc<Pipeline>,
    registry: Arc<Registry>,
    last_error: Arc<Mutex<Option<String>>>,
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
        .setup(move |app| {
            setup(app.handle(), data_dir.clone())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            update_settings,
            get_status,
            list_input_devices,
            open_settings,
            module_call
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
    let pipeline = Pipeline::spawn(Deps {
        capture: capture.clone(),
        engine: engine.clone(),
        settings: settings.clone(),
        bus: bus.clone(),
        stages: registry.clone(),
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

    setup_tray(app, &bus)?;

    registry.start(ModuleContext {
        app: Some(app.clone()),
        settings: settings.clone(),
        bus: bus.clone(),
        data_dir: data_dir.clone(),
    });

    let core = Arc::new(Core {
        settings,
        bus,
        engine,
        capture,
        pipeline,
        registry,
        last_error,
        data_dir,
    });
    register_hotkeys(app, &core);
    app.manage(core);
    log::info!("ready");
    Ok(())
}

fn register_hotkeys(app: &AppHandle, core: &Arc<Core>) {
    let s = core.settings.get();
    let pipeline = core.pipeline.clone();
    let sink = move |e: HotkeyEvent| {
        let at_ms = pipeline.now_ms();
        pipeline.send(match e {
            HotkeyEvent::PttDown => Input::PttDown { at_ms },
            HotkeyEvent::PttUp => Input::PttUp { at_ms },
            HotkeyEvent::Toggle => Input::Toggle { at_ms },
        });
    };
    match hotkey::register(app, &s.hotkey_ptt, &s.hotkey_toggle, sink) {
        Ok(()) => log::info!(
            "hotkeys: {} (hold), {} (toggle)",
            s.hotkey_ptt,
            s.hotkey_toggle
        ),
        Err(message) => {
            log::warn!("hotkeys: {message}");
            core.bus.publish(Event::Error {
                stage: "hotkey".into(),
                message,
            })
        }
    }
}

fn tray_image(state: PipelineState) -> Image<'static> {
    let bytes: &'static [u8] = match state {
        PipelineState::Idle => include_bytes!("../../design/icons/final/tray-idle.png"),
        PipelineState::Recording => include_bytes!("../../design/icons/final/tray-recording.png"),
        _ => include_bytes!("../../design/icons/final/tray-refining.png"),
    };
    Image::from_bytes(bytes).expect("embedded tray icon")
}

fn setup_tray(app: &AppHandle, bus: &Arc<EventBus>) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", "Status: idle", false, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&status, &sep, &settings, &quit])?;
    let tray = TrayIconBuilder::with_id("main")
        .icon(tray_image(PipelineState::Idle))
        .tooltip("Trispr Flow Lite")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "settings" => open_settings_window(app),
            "quit" => app.exit(0),
            _ => {}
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
    bus.subscribe(move |e| match e {
        Event::StateChanged { state } => {
            let _ = tray.set_icon(Some(tray_image(*state)));
            let label = serde_json::to_value(state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let _ = status.set_text(format!("Status: {label}"));
        }
        Event::Error { stage, .. } => {
            let _ = status.set_text(format!("Status: {stage} error, see settings"));
        }
        _ => {}
    });
    Ok(())
}

pub fn open_settings_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    // Destroyed on close (default), so its memory returns (M6).
    let built = WebviewWindowBuilder::new(
        app,
        "settings",
        WebviewUrl::App("settings/index.html".into()),
    )
    .title("Trispr Flow Lite")
    .inner_size(720.0, 680.0)
    .min_inner_size(480.0, 400.0)
    .build();
    if let Err(e) = built {
        log::error!("settings window: {e}");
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
}

#[tauri::command]
fn get_settings(core: State<'_, Arc<Core>>) -> Settings {
    core.settings.get()
}

#[tauri::command]
async fn update_settings(
    app: AppHandle,
    core: State<'_, Arc<Core>>,
    patch: Value,
) -> Result<Settings, String> {
    let before = core.settings.get();
    let after = core.settings.update(&patch, |s| {
        hotkey::validate(&s.hotkey_ptt, &s.hotkey_toggle)
    })?;
    if (&before.hotkey_ptt, &before.hotkey_toggle) != (&after.hotkey_ptt, &after.hotkey_toggle) {
        register_hotkeys(&app, &core);
    }
    if audio_config(&before) != audio_config(&after) {
        core.capture.configure(audio_config(&after));
    }
    if engine::resolve_paths(&before) != engine::resolve_paths(&after) {
        core.engine.stop();
    }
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
        data_dir: core.data_dir.display().to_string(),
        modules: core.registry.infos(),
    }
}

#[tauri::command]
async fn list_input_devices() -> Vec<String> {
    audio::input_device_names()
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
