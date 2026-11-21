//! Overlay: a small always-on-top indicator (recording with level,
//! transcribing, refining, short messages for dropped takes and errors).
//!
//! One webview, label `overlay`, created hidden when the module starts and
//! kept alive (M12: 300 ms to create, 7 ms to show). It never takes focus and
//! is click-through, except while it is the idle dot or in move mode, when it
//! can be dragged. Position and monitor are stored in `modules.overlay`.
//!
//! All state lives on one worker thread that blocks on a channel. Its only
//! timeouts exist while a message is showing or a drag is being saved, so an
//! idle overlay has no timer. `view.rs` (what to show) and `place.rs` (where)
//! are pure and tested; this file is the window glue.

mod place;
mod view;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use crate::core::pipeline::PipelineState;
use crate::core::settings::SettingsStore;
use place::{Mon, Rect, Saved};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use view::{Model, Options, Preset, View, LIVE_DEFAULT, LIVE_MAX, LIVE_MIN};

const NAME: &str = "overlay";
/// Rust to the overlay webview: the current `View`.
const VIEW_EVENT: &str = "overlay:view";
/// A drag is saved once the window has been still for this long.
const SAVE_DELAY: Duration = Duration::from_millis(400);

/// `modules.overlay` in settings.json, next to `enabled`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    /// Show a small dot while idle. Off: nothing on screen outside a dictation.
    show_idle: bool,
    /// `compact` (one pill) or `live` (card with the running text).
    preset: Preset,
    /// Width of the live card in logical px, set by dragging its edge in move mode.
    live_width: u32,
    position: Option<Saved>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            show_idle: false,
            preset: Preset::Compact,
            live_width: LIVE_DEFAULT,
            position: None,
        }
    }
}

impl Config {
    fn options(&self) -> Options {
        Options::new(self.show_idle, self.preset, self.live_width)
    }
}

enum Msg {
    Event(Event),
    /// Position or size of the window changed (by us or by the user).
    Changed,
    ResetPosition,
    MoveMode(bool),
    Stop,
}

// The module is a unit struct (core builds it as `overlay::Overlay`), so the
// running worker is reachable through these.
static WORKER: Mutex<Option<Sender<Msg>>> = Mutex::new(None);
static VIEW: Mutex<Option<View>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn send(msg: Msg) -> bool {
    lock(&WORKER)
        .as_ref()
        .is_some_and(|tx| tx.send(msg).is_ok())
}

pub struct Overlay;

impl Module for Overlay {
    fn name(&self) -> &'static str {
        NAME
    }

    fn default_enabled(&self) -> bool {
        true
    }

    fn init(&self, ctx: &ModuleContext) -> Result<(), String> {
        // No app in the headless self-test: nothing to show.
        let Some(app) = ctx.app.clone() else {
            return Ok(());
        };
        let window = ensure_window(&app).map_err(|e| format!("cannot create the window: {e}"))?;
        let cfg: Config = ctx.settings.get().module_config(NAME);
        let (tx, rx) = channel();
        *lock(&WORKER) = Some(tx);
        let worker = Worker {
            app,
            window,
            settings: ctx.settings.clone(),
            model: Model::new(cfg.options()),
            cfg,
            shown: View::hidden(),
            applied: None,
            resizable: false,
            save_at: None,
        };
        std::thread::Builder::new()
            .name("overlay".into())
            .spawn(move || worker.run(rx))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn on_event(&self, _ctx: &ModuleContext, event: &Event) {
        // Level (20 per second) goes to the webview on the shared event channel; the model does not need it.
        // Partial text (a few per second) is the live preview.
        if matches!(
            event,
            Event::StateChanged { .. }
                | Event::Dropped { .. }
                | Event::Error { .. }
                | Event::Partial { .. }
                | Event::SettingsChanged
        ) {
            send(Msg::Event(event.clone()));
        }
    }

    fn command(&self, ctx: &ModuleContext, method: &str, args: Value) -> Result<Value, String> {
        match method {
            "get_view" => Ok(serde_json::to_value(
                lock(&VIEW).clone().unwrap_or_else(View::hidden),
            )
            .unwrap_or(Value::Null)),
            "reset_position" => {
                send(Msg::ResetPosition);
                Ok(Value::Null)
            }
            "move_mode" => {
                let on = args.get("on").and_then(Value::as_bool).unwrap_or(true);
                send(Msg::MoveMode(on));
                Ok(Value::Null)
            }
            // Test hook: publish an event as if the core had, to see every state
            // without pressing keys. Off unless TFL_OVERLAY_TEST is set.
            "inject" if std::env::var_os("TFL_OVERLAY_TEST").is_some() => {
                let event = parse_event(&args).ok_or("unknown event")?;
                ctx.bus.publish(event);
                Ok(Value::Null)
            }
            _ => Err(format!("overlay: unknown method '{method}'")),
        }
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        if let Some(tx) = lock(&WORKER).take() {
            let _ = tx.send(Msg::Stop);
        }
        *lock(&VIEW) = None;
    }
}

/// A fresh overlay window, created hidden. One that is still around (switched
/// off and on again within a moment) is destroyed first: it may already be on
/// its way out, and the label must be free for the new one.
fn ensure_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(old) = app.get_webview_window(NAME) {
        let _ = old.destroy();
        for _ in 0..100 {
            if app.get_webview_window(NAME).is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let window = WebviewWindowBuilder::new(
        app,
        NAME,
        WebviewUrl::App("modules/overlay/index.html".into()),
    )
    .title("Trispr Flow Lite overlay")
    .inner_size(44.0, 32.0)
    .visible(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .resizable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focusable(false)
    .focused(false)
    .build()?;
    window.on_window_event(|e| {
        if matches!(e, WindowEvent::Moved(_) | WindowEvent::Resized(_)) {
            send(Msg::Changed);
        }
    });
    Ok(window)
}

struct Worker {
    app: AppHandle,
    window: WebviewWindow,
    settings: Arc<SettingsStore>,
    cfg: Config,
    model: Model,
    shown: View,
    /// Where this worker last put the window; a move to anywhere else was the user.
    applied: Option<(i32, i32)>,
    /// The window has a sizing border: only in move mode of the live preset.
    resizable: bool,
    save_at: Option<Instant>,
}

impl Worker {
    fn run(mut self, rx: Receiver<Msg>) {
        self.refresh();
        loop {
            let next = [self.model.deadline(), self.save_at]
                .into_iter()
                .flatten()
                .min();
            let got = match next {
                None => match rx.recv() {
                    Ok(m) => Some(m),
                    Err(_) => return,
                },
                Some(t) => match rx.recv_timeout(t.saturating_duration_since(Instant::now())) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
            };
            let now = Instant::now();
            if let Some(m) = got {
                if !self.handle(m, now) {
                    let _ = self.window.destroy();
                    return;
                }
            }
            self.model.tick(now);
            if self.save_at.is_some_and(|t| t <= now) {
                self.save_at = None;
                self.persist_geometry();
            }
            self.refresh();
        }
    }

    /// `false` ends the worker.
    fn handle(&mut self, msg: Msg, now: Instant) -> bool {
        match msg {
            Msg::Event(Event::SettingsChanged) => {
                self.cfg = self.settings.get().module_config(NAME);
                self.model.set_options(self.cfg.options());
            }
            Msg::Event(e) => self.model.on_event(&e, now),
            Msg::Changed => {
                if self.shown.visible() {
                    self.save_at = Some(now + SAVE_DELAY);
                }
            }
            Msg::ResetPosition => {
                self.store_position(None);
                // Re-place at once when visible.
                self.shown = View::hidden();
            }
            Msg::MoveMode(on) => self.model.set_move_mode(on),
            Msg::Stop => return false,
        }
        true
    }

    /// Show what the model says, if that changed.
    fn refresh(&mut self) {
        let v = self.model.view();
        if v == self.shown {
            return;
        }
        let was_visible = self.shown.visible();
        if v.visible() {
            if v.interactive != self.shown.interactive || !was_visible {
                let _ = self.window.set_ignore_cursor_events(!v.interactive);
            }
            // A bigger window first, so the new content is not clipped; a smaller one after.
            let grows = v.w * v.h >= self.shown.w * self.shown.h;
            if grows {
                self.place(&v);
            }
            let _ = self.app.emit_to(NAME, VIEW_EVENT, &v);
            if !grows {
                self.place(&v);
            }
            if !was_visible {
                let _ = self.window.show();
            }
        } else {
            let _ = self.window.hide();
            self.set_resizable(false);
            let _ = self.app.emit_to(NAME, VIEW_EVENT, &v);
        }
        *lock(&VIEW) = Some(v.clone());
        self.shown = v;
    }

    /// Size and position for `v`: the saved spot (or the safe one) checked against today's monitors.
    fn place(&mut self, v: &View) {
        let mons = self.monitors();
        let size = v.size();
        if let Some((x, y)) = place::resolve(self.cfg.position.as_ref(), size, &mons) {
            let _ = self.window.set_position(PhysicalPosition::new(x, y));
            self.applied = Some((x, y));
        }
        // Move mode of the live card: the user may drag the right edge, but only the width changes.
        let resizable = v.kind == view::Kind::Move && v.lines > 0;
        self.set_resizable(resizable);
        let _ = self.window.set_size(LogicalSize::new(size.0, size.1));
        if resizable {
            let _ = self
                .window
                .set_min_size(Some(LogicalSize::new(f64::from(LIVE_MIN), size.1)));
            let _ = self
                .window
                .set_max_size(Some(LogicalSize::new(f64::from(LIVE_MAX), size.1)));
        }
    }

    /// The sizing border exists only while it is needed.
    fn set_resizable(&mut self, on: bool) {
        if on == self.resizable {
            return;
        }
        let _ = self.window.set_resizable(on);
        if !on {
            let _ = self.window.set_min_size(None::<LogicalSize<f64>>);
            let _ = self.window.set_max_size(None::<LogicalSize<f64>>);
        }
        self.resizable = on;
    }

    fn monitors(&self) -> Vec<Mon> {
        let primary = self
            .window
            .primary_monitor()
            .ok()
            .flatten()
            .and_then(|m| m.name().cloned());
        let list = self.window.available_monitors().unwrap_or_default();
        list.iter()
            .map(|m| {
                let name = m.name().cloned().unwrap_or_default();
                let (p, s) = (m.position(), m.size());
                let wa = m.work_area();
                Mon {
                    bounds: Rect {
                        x: p.x,
                        y: p.y,
                        w: s.width as i32,
                        h: s.height as i32,
                    },
                    work: Rect {
                        x: wa.position.x,
                        y: wa.position.y,
                        w: wa.size.width as i32,
                        h: wa.size.height as i32,
                    },
                    scale: m.scale_factor(),
                    primary: primary.as_ref() == Some(&name),
                    name,
                }
            })
            .collect()
    }

    /// The window stopped moving or resizing: store what the user changed.
    fn persist_geometry(&mut self) {
        if !self.shown.visible() {
            return;
        }
        let (Ok(pos), Ok(size)) = (self.window.outer_position(), self.window.outer_size()) else {
            return;
        };
        let live_card = self.resizable;
        if live_card {
            let scale = self.window.scale_factor().unwrap_or(1.0);
            let width = (f64::from(size.width) / scale).round();
            if (width - self.shown.w).abs() > 2.0 {
                let width = width.clamp(f64::from(LIVE_MIN), f64::from(LIVE_MAX)) as u32;
                self.store(json!({ "live_width": width }));
                self.cfg.live_width = width;
                self.model.set_options(self.cfg.options());
            }
        }
        if self
            .applied
            .is_some_and(|(x, y)| (x - pos.x).abs() <= 1 && (y - pos.y).abs() <= 1)
        {
            return;
        }
        let saved = place::to_saved(
            pos.x,
            pos.y,
            size.width as i32,
            size.height as i32,
            &self.monitors(),
        );
        if saved.is_some() {
            self.applied = Some((pos.x, pos.y));
            self.store_position(saved);
            // The compact pill is dropped where wanted: move mode is over.
            // The live card stays until "Done", because it may still need its width.
            if !live_card {
                self.model.set_move_mode(false);
            }
        }
    }

    fn store(&mut self, fields: Value) {
        let patch = json!({"modules": {NAME: fields}});
        if let Err(e) = self.settings.update(&patch, |_| Ok(())) {
            log::warn!("overlay: cannot save: {e}");
        }
    }

    fn store_position(&mut self, saved: Option<Saved>) {
        self.store(json!({ "position": saved }));
        self.cfg.position = saved;
    }
}

/// Test hook input: `{"type": "...", ...}` in the shape of `Event`'s JSON.
fn parse_event(v: &Value) -> Option<Event> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Some(match v.get("type")?.as_str()? {
        "state_changed" => Event::StateChanged {
            state: match text("state")?.as_str() {
                "idle" => PipelineState::Idle,
                "recording" => PipelineState::Recording,
                "transcribing" => PipelineState::Transcribing,
                "refining" => PipelineState::Refining,
                "pasting" => PipelineState::Pasting,
                _ => return None,
            },
        },
        "level" => Event::Level {
            rms: v.get("rms")?.as_f64()? as f32,
        },
        "partial" => Event::Partial {
            text: text("text")?,
        },
        "dropped" => Event::Dropped {
            reason: text("reason")?,
        },
        "error" => Event::Error {
            stage: text("stage")?,
            message: text("message")?,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_and_tolerates_junk() {
        let c: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"enabled": true, "show_idle": "yes", "position": {"monitor": "D2", "x": 5, "y": 6}}),
        );
        assert!(!c.show_idle, "wrong type keeps the default");
        assert_eq!(
            c.position,
            Some(Saved {
                monitor: "D2".into(),
                x: 5,
                y: 6
            })
        );
        assert_eq!(Config::default().position, None);
        assert_eq!(c.preset, Preset::Compact);
        assert_eq!(c.live_width, LIVE_DEFAULT);
    }

    #[test]
    fn preset_and_width_come_from_settings() {
        let c: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"preset": "live", "live_width": 9000}),
        );
        assert_eq!(c.preset, Preset::Live);
        let o = c.options();
        assert_eq!(o.live_width, LIVE_MAX, "an absurd stored width is clamped");
        let bad: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"preset": "huge"}),
        );
        assert_eq!(
            bad.preset,
            Preset::Compact,
            "unknown preset keeps the default"
        );
    }

    #[test]
    fn position_patch_sets_and_clears() {
        use crate::core::settings::{Settings, SettingsStore};
        let s = SettingsStore::in_memory(Settings::default());
        s.ensure_module(NAME, true);
        let saved = Saved {
            monitor: "D2".into(),
            x: 1,
            y: 2,
        };
        s.update(&json!({"modules": {NAME: {"position": saved}}}), |_| Ok(()))
            .unwrap();
        let c: Config = s.get().module_config(NAME);
        assert_eq!(c.position, Some(saved));
        assert!(s.get().module_enabled(NAME, false), "enabled survives");
        s.update(&json!({"modules": {NAME: {"position": null}}}), |_| Ok(()))
            .unwrap();
        let c: Config = s.get().module_config(NAME);
        assert_eq!(c.position, None);
    }

    #[test]
    fn test_hook_parses_events() {
        assert_eq!(
            parse_event(&json!({"type": "state_changed", "state": "recording"})),
            Some(Event::StateChanged {
                state: PipelineState::Recording
            })
        );
        assert_eq!(
            parse_event(&json!({"type": "level", "rms": 0.5})),
            Some(Event::Level { rms: 0.5 })
        );
        assert_eq!(
            parse_event(&json!({"type": "partial", "text": "hello"})),
            Some(Event::Partial {
                text: "hello".into()
            })
        );
        assert_eq!(
            parse_event(&json!({"type": "error", "stage": "paste", "message": "x"})),
            Some(Event::Error {
                stage: "paste".into(),
                message: "x".into()
            })
        );
        assert_eq!(
            parse_event(&json!({"type": "state_changed", "state": "?"})),
            None
        );
        assert_eq!(parse_event(&json!({"type": "nope"})), None);
    }
}
