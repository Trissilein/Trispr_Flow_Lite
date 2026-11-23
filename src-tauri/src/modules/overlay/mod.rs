//! Overlay: a small always-on-top indicator (recording with level,
//! transcribing, refining, short messages for dropped takes and errors).
//!
//! One webview, label `overlay`, created hidden when the module starts and
//! kept alive (M12: 300 ms to create, 7 ms to show). It never takes focus and
//! is click-through, except while it is the idle card dot or in move mode,
//! when it can be dragged. Three styles (`card`, `dot`, `bar`, see `view.rs`).
//!
//! The overlay follows the mouse cursor to the monitor it is on, lazily. The
//! position is one anchor, percent of that monitor's work area (`place.rs`), so
//! it sits at the same spot on every monitor. Every change of what is shown
//! (a take starts, transcribing, a message) places the overlay on the monitor
//! under the cursor first; that is the binding part. While a take records, the
//! level events that arrive anyway trigger one more look, at most once per
//! `LOOK_EVERY`, so a cursor that crosses to another monitor while you record
//! is followed. The idle marker has its own timer of the same period, the only
//! one (see `next_look`). Nothing else asks (not while transcribing or refining).
//! Every look also puts the window back on top of the other topmost windows (`pin`).
//!
//! All state lives on one worker thread that blocks on a channel; every window
//! call is made there. Its only timeouts: a message showing and a drag being
//! saved. `view.rs` (what to show) and `place.rs` (where) are pure and tested;
//! this file is the window glue.

mod place;
mod view;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use crate::core::pipeline::PipelineState;
use crate::core::settings::SettingsStore;
use crate::core::{spawn, Lock};
use place::{Anchor, Follow, Mon, Rect, Saved};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use view::{
    Kind, Model, Options, Style, View, LIVE_DEFAULT, LIVE_MAX, LIVE_MIN, OPACITY_DEFAULT, SNAP_PCT,
};

const NAME: &str = "overlay";
/// Label of the move grid, a window over the overlay's monitor in move mode; a click on it ends the mode.
/// `module-` gives it the default capability (`module_call`).
const GRID: &str = "module-overlay-grid";
/// Rust to the overlay webview: the current `View`.
const VIEW_EVENT: &str = "overlay:view";
/// A drag is saved once the window has been still for this long.
const SAVE_DELAY: Duration = Duration::from_millis(400);
/// How often the overlay looks for the cursor on another monitor (and re-asserts
/// topmost) while a take records or the idle marker is on screen: one look a
/// second felt slow (the owner, 2026-11-23). While recording it rides on the level events
/// (40 a second) and costs a time comparison for all but one of ten.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// After a window move by the user, the overlay does not jump back for this long.
const DRAG_HOLD: Duration = Duration::from_millis(1500);

/// `modules.overlay` in settings.json, next to `enabled`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    style: Style,
    /// Keep the overlay on screen between dictations: the card's dot, or the
    /// meter at its minimum size. Off: nothing on screen outside a dictation.
    show_idle: bool,
    /// Width of the live card in logical px, set by dragging its edge in move mode.
    live_width: u32,
    /// Percent of a monitor's work area; `None` = bottom centre.
    anchor: Option<Anchor>,
    /// Percent, for every style; the idle marker shows at a fixed share of it (view.rs).
    opacity: u8,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            style: Style::Card,
            show_idle: false,
            live_width: LIVE_DEFAULT,
            anchor: None,
            opacity: OPACITY_DEFAULT,
        }
    }
}

enum Msg {
    Event(Event),
    /// Position or size of the window changed (by us or by the user).
    Changed,
    /// Look where the cursor is (throttled, from level events).
    Check,
    MoveMode(bool),
    /// The page drags the window: `Some(true)` pointer down, `None` a step, `Some(false)` released.
    Drag(Option<bool>),
    /// A setting is being tuned: show a sample of it, with this opacity if given (saved later by the settings page).
    Preview(Kind, Option<u8>),
    Stop,
}

// The module is a unit struct (core builds it as `overlay::Overlay`), so the
// running worker is reachable through these.
static WORKER: Mutex<Option<Sender<Msg>>> = Mutex::new(None);
static VIEW: Mutex<Option<View>> = Mutex::new(None);
/// When the cursor was last looked at for a recording take.
static LAST_CHECK: Mutex<Option<Instant>> = Mutex::new(None);
/// Test hook (`TFL_OVERLAY_TEST`): where the worker believes the cursor is.
static TEST_CURSOR: Mutex<Option<(f64, f64)>> = Mutex::new(None);

fn send(msg: Msg) -> bool {
    WORKER
        .locked()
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
        let settings = ctx.settings.clone();
        let (cfg, live) = read_config(&settings);
        let (tx, rx) = channel();
        *WORKER.locked() = Some(tx);
        let worker = Worker {
            app,
            window,
            settings,
            model: Model::new(options(&cfg, live)),
            cfg,
            live,
            shown: View::hidden(),
            applied: None,
            resizable: false,
            save_at: None,
            mons: Vec::new(),
            cur_mon: None,
            changed_at: None,
            look_at: None,
            grid: None,
            grab: None,
        };
        spawn("overlay", move || worker.run(rx)).map_err(|e| e.to_string())
    }

    fn on_event(&self, _ctx: &ModuleContext, event: &Event) {
        // Level (40 per second) goes to the webview on the shared event channel; the
        // model does not need it, but it paces the cursor look while recording.
        // Partial text (a few per second) is the live preview.
        let now = Instant::now();
        match event {
            Event::StateChanged { state } if *state == PipelineState::Recording => {
                // The take start places the overlay itself; the first look comes a moment later.
                *LAST_CHECK.locked() = Some(now);
            }
            Event::Level { .. } if throttle(&mut LAST_CHECK.locked(), now, LOOK_EVERY) => {
                send(Msg::Check);
            }
            _ => {}
        }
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
                VIEW.locked().clone().unwrap_or_else(View::hidden),
            )
            .unwrap_or(Value::Null)),
            "drag" => {
                send(Msg::Drag(args["phase"].as_bool()));
                Ok(Value::Null)
            }
            "move_mode" => {
                let on = args.get("on").and_then(Value::as_bool).unwrap_or(true);
                send(Msg::MoveMode(on));
                Ok(Value::Null)
            }
            // The settings page while a slider or colour moves: a sample for a second, no move mode.
            // `what` "pulse": refining; otherwise a take (with live text when that is on), at `opacity` if given.
            "preview" | "preview_opacity" => {
                let kind = if args["what"] == "pulse" {
                    Kind::Refining
                } else {
                    Kind::Recording
                };
                let opacity = args["opacity"].as_u64().map(|v| v.min(100) as u8);
                send(Msg::Preview(kind, opacity));
                Ok(Value::Null)
            }
            // Test hooks, off unless TFL_OVERLAY_TEST is set. `inject`: publish an
            // event as if the core had, to see every state without pressing keys.
            // `cursor`: pretend the mouse is at {x, y} (physical px); null = the real one.
            "inject" if test_hooks() => {
                let event = parse_event(&args).ok_or("unknown event")?;
                ctx.bus.publish(event);
                Ok(Value::Null)
            }
            "cursor" if test_hooks() => {
                let at = |k: &str| args.get(k).and_then(Value::as_f64);
                *TEST_CURSOR.locked() = at("x").zip(at("y"));
                Ok(Value::Null)
            }
            _ => Err(format!("overlay: unknown method '{method}'")),
        }
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        if let Some(tx) = WORKER.locked().take() {
            let _ = tx.send(Msg::Stop);
        }
        *VIEW.locked() = None;
        *TEST_CURSOR.locked() = None;
    }
}

fn test_hooks() -> bool {
    std::env::var_os("TFL_OVERLAY_TEST").is_some()
}

/// The module's settings and whether the live transcript module is on.
fn read_config(settings: &SettingsStore) -> (Config, bool) {
    let s = settings.get();
    (
        s.module_config(NAME),
        s.module_enabled("live_transcript", false),
    )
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
    let window = bare_window(app, NAME)?;
    window.on_window_event(|e| {
        if matches!(e, WindowEvent::Moved(_) | WindowEvent::Resized(_)) {
            send(Msg::Changed);
        }
    });
    Ok(window)
}

/// A hidden, borderless, transparent, topmost window of the overlay page that never takes focus.
/// The page draws the move grid when its label is `GRID` (main.ts).
fn bare_window(app: &AppHandle, label: &str) -> tauri::Result<WebviewWindow> {
    let url = WebviewUrl::App("modules/overlay/index.html".into());
    WebviewWindowBuilder::new(app, label, url)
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
        .build()
}

/// The settings patch that moves a 0.2.0 config to the anchor format: the old
/// `position` (monitor name plus top-left offset) becomes an anchor, and it and
/// `preset` (compact or live, now chosen by the live transcript module) are
/// removed. `None` when nothing old is there. A position on a monitor that is
/// gone is dropped: the overlay starts at the default.
fn migration(raw: &Value, mons: &[Mon]) -> Option<Value> {
    let (old_pos, old_preset) = (raw.get("position"), raw.get("preset"));
    if old_pos.is_none() && old_preset.is_none() {
        return None;
    }
    let mut patch = json!({"position": null, "preset": null});
    let has_anchor = raw.get("anchor").is_some_and(|a| !a.is_null());
    if let Some(saved) = old_pos
        .filter(|_| !has_anchor)
        .and_then(|p| serde_json::from_value::<Saved>(p.clone()).ok())
    {
        if let Some(a) = place::migrate(&saved, view::CARD_DOT, mons) {
            patch["anchor"] = json!(a);
        }
    }
    Some(patch)
}

struct Worker {
    app: AppHandle,
    window: WebviewWindow,
    settings: Arc<SettingsStore>,
    cfg: Config,
    /// The live transcript module is on.
    live: bool,
    model: Model,
    shown: View,
    /// Where this worker last put the window; a move to anywhere else was the user.
    applied: Option<(i32, i32)>,
    /// The window has a sizing border: only in move mode of the live card.
    resizable: bool,
    save_at: Option<Instant>,
    /// Monitors as last read; read again when the overlay appears or the cursor is on none of them.
    mons: Vec<Mon>,
    /// Name of the monitor the window is on.
    cur_mon: Option<String>,
    /// Last move or resize event of the window.
    changed_at: Option<Instant>,
    /// Next look at the cursor, only while the idle marker is shown.
    look_at: Option<Instant>,
    /// While the page drags the window: the cursor's offset from the window's top-left, physical px.
    grab: Option<(i32, i32)>,
    /// Move mode: the grid window and the monitor it covers.
    grid: Option<(WebviewWindow, String)>,
}

/// When the idle marker next looks for the cursor: `LOOK_EVERY` after it appeared or was last
/// looked at; never when something else is shown.
fn next_look(kind: Kind, due: Option<Instant>, now: Instant) -> Option<Instant> {
    (kind == Kind::Idle).then(|| due.unwrap_or(now + LOOK_EVERY))
}

impl Worker {
    fn run(mut self, rx: Receiver<Msg>) {
        pin(&self.window);
        self.refresh_monitors();
        self.migrate();
        self.refresh();
        loop {
            let next = [self.model.deadline(), self.save_at, self.look_at]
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
                    let _ = self.grid.take().map(|(g, _)| g.destroy());
                    return;
                }
            }
            self.model.tick(now);
            if self.save_at.is_some_and(|t| t <= now) {
                self.save_at = None;
                self.persist_geometry();
            }
            if self.look_at.is_some_and(|t| t <= now) {
                self.look_at = None;
                self.follow_tick(now);
            }
            self.refresh();
            self.look_at = next_look(self.shown.kind, self.look_at, now);
        }
    }

    /// `false` ends the worker.
    fn handle(&mut self, msg: Msg, now: Instant) -> bool {
        match msg {
            Msg::Event(Event::SettingsChanged) => {
                (self.cfg, self.live) = read_config(&self.settings);
                self.model.set_options(self.options());
            }
            Msg::Event(e) => self.model.on_event(&e, now),
            Msg::Changed => {
                // A move by our own `place` is not the user dragging: counting it held the
                // next look back for `DRAG_HOLD` (the interactive idle card).
                let at = self.window.outer_position().ok().map(|p| (p.x, p.y));
                if at.is_none_or(|p| moved_by_user(p, self.applied)) {
                    self.changed_at = Some(now);
                }
                if self.shown.visible() {
                    self.save_at = Some(now + SAVE_DELAY);
                }
                if self.shown.kind == Kind::Move {
                    let centred = self
                        .dropped_anchor()
                        .is_some_and(|a| place::snap_centre(a, SNAP_PCT).1);
                    self.model.set_centred(centred);
                    self.sync_grid();
                }
            }
            Msg::Check => self.follow_tick(now),
            Msg::MoveMode(on) => {
                // A width just dragged is stored before the mode ends (Done, a click on the grid).
                if !on && self.save_at.take().is_some() {
                    self.persist_geometry();
                }
                self.model.set_move_mode(on);
            }
            Msg::Drag(phase) => self.drag(phase),
            Msg::Preview(kind, opacity) => {
                if let Some(v) = opacity {
                    self.cfg.opacity = v;
                    self.model.set_options(self.options());
                }
                self.model.preview(kind, now);
            }
            Msg::Stop => return false,
        }
        true
    }

    fn options(&self) -> Options {
        options(&self.cfg, self.live)
    }

    /// The anchor of where the window is now, if it is on a monitor.
    fn dropped_anchor(&self) -> Option<Anchor> {
        let pos = self.window.outer_position().ok()?;
        place::to_anchor(pos.x, pos.y, self.shown.origin, &self.mons)
    }

    /// A 0.2.0 position and preset become the anchor and the live transcript switch.
    fn migrate(&mut self) {
        let raw = self
            .settings
            .get()
            .modules
            .get(NAME)
            .cloned()
            .unwrap_or(Value::Null);
        if let Some(patch) = migration(&raw, &self.mons) {
            self.store(patch);
            (self.cfg, self.live) = read_config(&self.settings);
            self.model.set_options(self.options());
        }
    }

    /// Show what the model says, if that changed.
    fn refresh(&mut self) {
        let v = self.model.view();
        if v == self.shown {
            return;
        }
        let was_visible = self.shown.visible();
        if v.visible() {
            if !was_visible {
                // Screens may have changed while nothing was on show.
                self.refresh_monitors();
            }
            if v.interactive != self.shown.interactive || !was_visible {
                let _ = self.window.set_ignore_cursor_events(!v.interactive);
            }
            // Same state in the same box (new text, opacity, the snap guide while dragged):
            // no window call, or a drag would be pulled back to the stored anchor.
            let same_box = was_visible
                && v.kind == self.shown.kind
                && v.size() == self.shown.size()
                && v.origin == self.shown.origin;
            // A bigger window first, so the new content is not clipped; a smaller one after.
            let grows = v.w * v.h >= self.shown.w * self.shown.h;
            if grows && !same_box {
                self.place(&v);
            }
            let _ = self.app.emit_to(NAME, VIEW_EVENT, &v);
            if !grows && !same_box {
                self.place(&v);
            }
            if !was_visible {
                let _ = self.window.show();
            }
            // The window calls above may have rewritten the styles (tao keeps its own copy).
            pin(&self.window);
        } else {
            let _ = self.window.hide();
            self.set_resizable(false);
            let _ = self.app.emit_to(NAME, VIEW_EVENT, &v);
        }
        *VIEW.locked() = Some(v.clone());
        self.shown = v;
        self.sync_grid();
    }

    /// The window follows the cursor while the page holds the pointer, held on the centre line near it
    /// (`snap_x`). Windows' own move loop showed only an outline with "show window contents while
    /// dragging" off (R6). The drop is stored at once, so Done or a click on the grid right after keeps it.
    fn drag(&mut self, phase: Option<bool>) {
        if phase == Some(false) {
            if self.grab.take().is_some() {
                self.persist_geometry();
            }
            return;
        }
        let (Some((cx, cy)), Ok(p)) = (self.cursor(), self.window.outer_position()) else {
            return;
        };
        let (cx, cy) = (cx.round() as i32, cy.round() as i32);
        if phase == Some(true) {
            self.grab = Some((cx - p.x, cy - p.y));
        } else if let Some((gx, gy)) = self.grab {
            let (x, y) = (cx - gx, cy - gy);
            let x = place::snap_x(x, y, self.shown.origin, &self.mons, SNAP_PCT).unwrap_or(x);
            let _ = self.window.set_position(PhysicalPosition::new(x, y));
        }
    }

    /// Move mode: the grid over the work area of the monitor the overlay is on, under the overlay;
    /// it follows the overlay to another monitor. Created when move mode starts, destroyed after.
    fn sync_grid(&mut self) {
        if self.shown.kind != Kind::Move {
            let _ = self.grid.take().map(|(g, _)| g.destroy());
            return;
        }
        let pos = self.window.outer_position().ok();
        let Some((m, ..)) =
            pos.and_then(|p| place::holder(p.x, p.y, self.shown.origin, &self.mons))
        else {
            return;
        };
        if self.grid.as_ref().is_some_and(|(_, on)| *on == m.name) {
            return;
        }
        let grid = match self.grid.take() {
            Some((g, _)) => g,
            None => match bare_window(&self.app, GRID) {
                Ok(g) => g,
                Err(e) => return log::warn!("overlay: no grid: {e}"),
            },
        };
        let a = place::area(m);
        let _ = grid.set_position(PhysicalPosition::new(a.x, a.y));
        let _ = grid.set_size(PhysicalSize::new(a.w as u32, a.h as u32));
        let _ = grid.show();
        pin(&grid);
        pin(&self.window); // the overlay above its grid
        self.grid = Some((grid, m.name.clone()));
    }

    /// Where the mouse cursor is, physical px.
    fn cursor(&self) -> Option<(f64, f64)> {
        if let Some(c) = *TEST_CURSOR.locked() {
            return Some(c);
        }
        crate::core::platform::cursor_position().map(|(x, y)| (x as f64, y as f64))
    }

    /// The cursor is on another monitor: move there. Not while the user drags
    /// the window or in move mode, and not when the cursor cannot be read.
    fn follow_tick(&mut self, now: Instant) {
        let dragged = self.shown.interactive
            && self
                .changed_at
                .is_some_and(|t| now.saturating_duration_since(t) < DRAG_HOLD);
        if !self.shown.visible() {
            return;
        }
        pin(&self.window);
        if self.shown.kind == Kind::Move || dragged {
            return;
        }
        let Some(c) = self.cursor() else { return };
        let mut step = place::follow(c, self.cur_mon.as_deref(), &self.mons);
        if step == Follow::Refresh {
            self.refresh_monitors();
            step = place::follow(c, self.cur_mon.as_deref(), &self.mons);
        }
        if step == Follow::Move {
            let v = self.shown.clone();
            self.place(&v);
        }
    }

    /// Size and position for `v`: the anchor on the monitor under the cursor.
    fn place(&mut self, v: &View) {
        let cursor = self.cursor();
        // A cursor on no known monitor (screens changed while the overlay stayed on) means a stale list.
        if cursor.is_some_and(|c| place::follow(c, None, &self.mons) == Follow::Refresh) {
            self.refresh_monitors();
        }
        let Some(t) = place::target(
            self.cfg.anchor,
            v.origin,
            v.size(),
            cursor,
            self.cur_mon.as_deref(),
            &self.mons,
        ) else {
            return;
        };
        // Position first: the size is in pixels of the monitor the window is on by then.
        let _ = self.window.set_position(PhysicalPosition::new(t.x, t.y));
        // Move mode of the live card: the user may drag the right edge, but only the width changes.
        let resizable = v.kind == Kind::Move && v.style == Style::Card && v.lines > 0;
        self.set_resizable(resizable);
        let _ = self
            .window
            .set_size(PhysicalSize::new(t.w as u32, t.h as u32));
        if resizable {
            let h = v.h;
            let _ = self
                .window
                .set_min_size(Some(LogicalSize::new(f64::from(LIVE_MIN), h)));
            let _ = self
                .window
                .set_max_size(Some(LogicalSize::new(f64::from(LIVE_MAX), h)));
        }
        // What the system made of the request is the reference for "did the user move it".
        self.applied = self
            .window
            .outer_position()
            .ok()
            .map(|p| (p.x, p.y))
            .or(Some((t.x, t.y)));
        self.cur_mon = Some(t.monitor);
        pin(&self.window);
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

    fn refresh_monitors(&mut self) {
        self.mons = self.query_monitors();
    }

    fn query_monitors(&self) -> Vec<Mon> {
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
        // Only a window the user can drag is theirs to move.
        if !self.shown.visible() || !self.shown.interactive {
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
                self.model.set_options(self.options());
            }
        }
        if !moved_by_user((pos.x, pos.y), self.applied) {
            return;
        }
        // Move mode stays until "Done": a drop ending it hid the overlay in the moment it snapped (R6).
        if let Some(a) = place::to_anchor(pos.x, pos.y, self.shown.origin, &self.mons) {
            // Near the middle: exactly the middle (the drag already held the window there, `drag`).
            let (a, snapped) = place::snap_centre(a, SNAP_PCT);
            self.applied = Some((pos.x, pos.y));
            self.store(json!({ "anchor": a }));
            self.cfg.anchor = Some(a);
            if snapped {
                let v = self.shown.clone();
                self.place(&v);
            }
        }
    }

    fn store(&mut self, fields: Value) {
        let patch = json!({"modules": {NAME: fields}});
        if let Err(e) = self.settings.update(&patch, |_| Ok(())) {
            log::warn!("overlay: cannot save: {e}");
        }
    }
}

/// Extended window style that keeps a window out of Alt+Tab: a tool window, and not an app window.
/// `skip_taskbar` (tao) only removes the taskbar button; Alt+Tab lists every visible window
/// without an owner unless it is a tool window, and `WS_EX_NOACTIVATE` does not change that.
fn without_alt_tab(ex_style: isize) -> isize {
    const WS_EX_TOOLWINDOW: isize = 0x80;
    const WS_EX_APPWINDOW: isize = 0x4_0000;
    (ex_style | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW
}

/// Display options from the stored config.
fn options(cfg: &Config, live: bool) -> Options {
    Options::new(cfg.show_idle, cfg.style, live, cfg.live_width).with_opacity(cfg.opacity)
}

/// True when a window at `pos` was moved by the user: it is not where this worker last put it.
fn moved_by_user(pos: (i32, i32), applied: Option<(i32, i32)>) -> bool {
    !applied.is_some_and(|(x, y)| (x - pos.0).abs() <= 1 && (y - pos.1).abs() <= 1)
}

/// Out of Alt+Tab, and on top of every other window, topmost ones included, without taking
/// focus. Called after every show and placement and on every look: tao rewrites the extended
/// style when it shows the window or changes what clicks pass through (the tool window bit was
/// lost for the interactive card), and a topmost window that was raised later (a video player,
/// a borderless game, another tool's overlay) sits above ours until we ask again.
#[cfg(windows)]
fn pin(window: &WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        pin_hwnd(hwnd.0 as isize);
    }
}

#[cfg(windows)]
fn pin_hwnd(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };
    let hwnd = hwnd as _;
    // SAFETY: a window handle of ours; the calls read and write its extended style and Z order only.
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if without_alt_tab(ex) != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, without_alt_tab(ex));
        }
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

#[cfg(not(windows))]
fn pin(_: &WebviewWindow) {}

/// True at most once per `every`: the first call, then again once `every` has passed.
fn throttle(last: &mut Option<Instant>, now: Instant, every: Duration) -> bool {
    if last.is_some_and(|t| now.saturating_duration_since(t) < every) {
        return false;
    }
    *last = Some(now);
    true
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
    fn only_the_idle_marker_looks_for_the_cursor() {
        let now = Instant::now();
        assert_eq!(next_look(Kind::Idle, None, now), Some(now + LOOK_EVERY));
        assert!(
            LOOK_EVERY <= Duration::from_millis(250),
            "a second felt slow"
        );
        let due = now + Duration::from_millis(300);
        assert_eq!(
            next_look(Kind::Idle, Some(due), now),
            Some(due),
            "a pending look stays"
        );
        for kind in [
            Kind::Hidden,
            Kind::Recording,
            Kind::Refining,
            Kind::Move,
            Kind::Error,
        ] {
            assert_eq!(
                next_look(kind, Some(due), now),
                None,
                "no timer outside idle: {kind:?}"
            );
        }
    }

    #[test]
    fn config_defaults_and_tolerates_junk() {
        let c: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"enabled": true, "show_idle": "yes", "style": "hal", "anchor": {"x": 12.5, "y": 80.0}}),
        );
        assert!(!c.show_idle, "wrong type keeps the default");
        assert_eq!(c.style, Style::Card, "unknown style keeps the default");
        assert_eq!(c.anchor, Some(Anchor { x: 12.5, y: 80.0 }));
        assert_eq!(Config::default().anchor, None);
        assert_eq!(c.live_width, LIVE_DEFAULT);
        assert_eq!(c.opacity, OPACITY_DEFAULT);
        let o: Config =
            crate::core::settings::tolerant_from_value(Config::default(), &json!({"opacity": 35}));
        assert_eq!(options(&o, false).opacity, 35);
        let o: Config =
            crate::core::settings::tolerant_from_value(Config::default(), &json!({"opacity": 5}));
        assert_eq!(options(&o, false).opacity, 20, "never invisible");
        let bar: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"style": "bar", "live_width": 9000}),
        );
        assert_eq!(bar.style, Style::Bar);
        assert_eq!(
            Options::new(false, bar.style, true, bar.live_width).live_width,
            LIVE_MAX,
            "an absurd stored width is clamped"
        );
    }

    #[test]
    fn anchor_patch_sets_and_clears() {
        use crate::core::settings::{Settings, SettingsStore};
        let s = SettingsStore::in_memory(Settings::default());
        s.ensure_module(NAME, true);
        let a = Anchor { x: 40.25, y: 90.0 };
        s.update(&json!({"modules": {NAME: {"anchor": a}}}), |_| Ok(()))
            .unwrap();
        let (c, live) = read_config(&s);
        assert_eq!(c.anchor, Some(a));
        assert!(!live, "the live transcript module is off by default");
        assert!(s.get().module_enabled(NAME, false), "enabled survives");
        s.update(&json!({"modules": {NAME: {"anchor": null}}}), |_| Ok(()))
            .unwrap();
        assert_eq!(read_config(&s).0.anchor, None);
        s.ensure_module("live_transcript", true);
        assert!(read_config(&s).1);
    }

    fn home() -> Vec<Mon> {
        let mon = |name: &str, x: i32, w: i32, primary: bool| Mon {
            name: name.into(),
            bounds: Rect {
                x,
                y: 0,
                w,
                h: 1440,
            },
            work: Rect {
                x,
                y: 0,
                w,
                h: 1392,
            },
            scale: 1.0,
            primary,
        };
        vec![mon("D1", 0, 3440, true), mon("D2", 3440, 2560, false)]
    }

    #[test]
    fn old_config_is_migrated_once() {
        let raw = json!({"enabled": true, "preset": "live", "show_idle": true,
            "position": {"monitor": "D2", "x": 100, "y": 200}});
        let patch = migration(&raw, &home()).unwrap();
        assert_eq!(patch["position"], Value::Null, "removes the old key");
        assert_eq!(patch["preset"], Value::Null);
        let a: Anchor = serde_json::from_value(patch["anchor"].clone()).unwrap();
        assert_eq!((a.x, a.y), (4.49, 15.52));

        // applied to a store: the old keys are gone, the rest stays, a second run does nothing
        use crate::core::settings::{merge_patch, Settings};
        let mut value = serde_json::to_value(Settings::default()).unwrap();
        value["modules"][NAME] = raw;
        merge_patch(&mut value["modules"][NAME], &patch);
        let after = &value["modules"][NAME];
        assert!(after.get("position").is_none() && after.get("preset").is_none());
        assert_eq!(after["show_idle"], true);
        assert_eq!(after["enabled"], true);
        assert_eq!(migration(after, &home()), None);
    }

    #[test]
    fn migration_handles_missing_monitor_and_nothing_old() {
        let gone = json!({"position": {"monitor": "GONE", "x": 1, "y": 2}});
        let patch = migration(&gone, &home()).unwrap();
        assert_eq!(patch["position"], Value::Null);
        assert!(patch.get("anchor").is_none(), "start at the default");
        assert_eq!(migration(&json!({"enabled": true}), &home()), None);
        assert_eq!(migration(&Value::Null, &home()), None);
        // an anchor already there wins over a leftover position
        let both = json!({"anchor": {"x": 1.0, "y": 2.0},
            "position": {"monitor": "D1", "x": 5, "y": 5}});
        assert!(migration(&both, &home()).unwrap().get("anchor").is_none());
        // junk in the old key does not panic
        assert!(migration(&json!({"position": 7}), &home()).is_some());
    }

    #[test]
    fn alt_tab_style_changes_only_the_two_bits() {
        let noactivate_transparent_topmost = 0x0800_0000 | 0x20 | 0x8 | 0x8_0000;
        let with_app = noactivate_transparent_topmost | 0x4_0000;
        for ex in [0, noactivate_transparent_topmost, with_app] {
            let out = without_alt_tab(ex);
            assert_eq!(out & 0x80, 0x80, "tool window");
            assert_eq!(out & 0x4_0000, 0, "no app window");
            assert_eq!(
                out & !(0x80 | 0x4_0000),
                ex & !(0x80 | 0x4_0000),
                "the rest is kept"
            );
            assert_eq!(without_alt_tab(out), out, "again changes nothing");
        }
    }

    #[test]
    fn the_cursor_look_is_throttled() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut last = None;
        assert!(throttle(&mut last, t0, LOOK_EVERY), "the first one goes");
        assert!(!throttle(&mut last, ms(50), LOOK_EVERY));
        assert!(!throttle(&mut last, ms(249), LOOK_EVERY));
        assert!(throttle(&mut last, ms(250), LOOK_EVERY));
        assert!(
            !throttle(&mut last, ms(300), LOOK_EVERY),
            "counts from the last look"
        );
        // a recording take: 20 level events a second for 15 s give 60 looks, not 300
        let mut last = Some(t0);
        let looks = (1..=300)
            .filter(|i| throttle(&mut last, ms(i * 50), LOOK_EVERY))
            .count();
        assert_eq!(looks, 60);
    }

    #[test]
    fn a_take_start_places_without_waiting_for_a_look() {
        // The overlay sits on D1 (idle marker). A take starts while the cursor is on D2:
        // the new view makes the worker place at once (refresh -> place reads the cursor),
        // and the model asks for no timer.
        let t0 = Instant::now();
        let mut m = Model::new(Options::new(true, Style::Dot, false, LIVE_DEFAULT));
        let idle = m.view();
        m.on_event(
            &Event::StateChanged {
                state: PipelineState::Recording,
            },
            t0,
        );
        assert_ne!(m.view(), idle, "a changed view is what triggers placing");
        assert_eq!(m.deadline(), None);
        let mons = home();
        let at = |c| {
            place::target(
                None,
                (68.0, 68.0),
                (136.0, 136.0),
                Some(c),
                Some("D1"),
                &mons,
            )
        };
        assert_eq!(at((4000.0, 10.0)).unwrap().monitor, "D2");
        assert_eq!(at((100.0, 10.0)).unwrap().monitor, "D1");
    }

    /// What following costs, as CPU cycles of this process over 15 s, against the
    /// same loop without the work (the wake-ups of the loop itself are not ours:
    /// the level thread of a take exists anyway):
    /// - old: a timer every 250 ms that reads the cursor (60 checks)
    /// - new: 20 level events a second, `throttle` on each, a cursor look once a second
    /// - hidden: nothing runs (no timer, the worker blocks)
    ///
    /// Run: cargo test follow_cost -- --ignored --nocapture
    #[test]
    #[ignore = "measurement: 75 s"]
    fn follow_cost() {
        #[link(name = "kernel32")]
        extern "system" {
            fn QueryProcessCycleTime(process: isize, cycles: *mut u64) -> i32;
        }
        let cycles = || {
            let mut c = 0u64;
            unsafe { QueryProcessCycleTime(-1, &mut c) };
            c
        };
        let mons = home();
        let look = |current: &Option<String>| {
            let (x, y) = crate::core::platform::cursor_position().unwrap();
            let c = (f64::from(x), f64::from(y));
            let _ = place::follow(c, current.as_deref(), &mons);
            place::monitor_at(c, &mons).map(|m| m.name.clone())
        };
        let span = Duration::from_secs(15);
        let run = |every: Duration, work: &mut dyn FnMut()| {
            let (from, start) = (cycles(), Instant::now());
            while start.elapsed() < span {
                std::thread::sleep(every);
                work();
            }
            cycles() - from
        };
        std::thread::sleep(Duration::from_secs(1));
        let hidden_from = cycles();
        std::thread::sleep(span);
        let hidden = cycles() - hidden_from;
        let mut cur = None;
        let old_idle = run(Duration::from_millis(250), &mut || {});
        let old = run(Duration::from_millis(250), &mut || cur = look(&cur));
        let new_idle = run(Duration::from_millis(50), &mut || {});
        let (mut last, mut looks) = (Some(Instant::now()), 0u32);
        let new = run(Duration::from_millis(50), &mut || {
            if throttle(&mut last, Instant::now(), LOOK_EVERY) {
                cur = look(&cur);
                looks += 1;
            }
        });
        println!("hidden       15 s: {hidden} cycles");
        println!(
            "old timer    15 s: {old} cycles, loop alone {old_idle}, ours {}",
            old.saturating_sub(old_idle)
        );
        println!(
            "new on level 15 s: {new} cycles, {looks} looks, loop alone {new_idle}, ours {}",
            new.saturating_sub(new_idle)
        );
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

    #[test]
    fn only_a_move_we_did_not_make_is_the_user() {
        assert!(
            !moved_by_user((10, 20), Some((10, 20))),
            "our own placement"
        );
        assert!(
            !moved_by_user((11, 19), Some((10, 20))),
            "a pixel of rounding"
        );
        assert!(moved_by_user((40, 20), Some((10, 20))), "dragged");
        assert!(moved_by_user((10, 20), None), "never placed by us");
    }

    /// Two bare topmost windows far off screen (nothing flashes): the one made first sits below.
    /// `pin_hwnd` must lift it above the other, and give it the tool window style.
    #[cfg(windows)]
    #[test]
    fn pin_lifts_a_window_above_other_topmost_windows() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetWindow, GetWindowLongPtrW, GWL_EXSTYLE, GW_HWNDPREV,
            WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            WS_VISIBLE,
        };
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let make = |ex| unsafe {
            CreateWindowExW(
                ex,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP | WS_VISIBLE,
                20_000,
                0,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        // Is `a` somewhere above `b`? (Windows of higher bands, e.g. UI access, may sit in between.)
        let above = |a: *mut std::ffi::c_void, mut b: *mut std::ffi::c_void| unsafe {
            while !b.is_null() {
                b = GetWindow(b, GW_HWNDPREV);
                if b == a {
                    return true;
                }
            }
            false
        };
        let low = make(WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_APPWINDOW);
        let high = make(WS_EX_TOPMOST | WS_EX_NOACTIVATE);
        assert!(!low.is_null() && !high.is_null());
        // SAFETY: windows made here; Z order and styles are only read.
        unsafe {
            assert!(above(high, low), "the later window is above");
            pin_hwnd(low as isize);
            assert!(above(low, high), "pinned: above the other");
            let ex = GetWindowLongPtrW(low, GWL_EXSTYLE) as u32;
            assert_eq!(ex & WS_EX_TOPMOST, WS_EX_TOPMOST);
            assert_eq!(ex & WS_EX_TOOLWINDOW, WS_EX_TOOLWINDOW, "out of Alt+Tab");
            assert_eq!(ex & WS_EX_APPWINDOW, 0);
            DestroyWindow(low);
            DestroyWindow(high);
        }
    }
}
