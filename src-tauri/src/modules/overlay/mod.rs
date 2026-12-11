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
//! call is made there. Its only timeouts: a message showing, the idle look and the end of a screen flash (`cue.rs`). `view.rs` (what to show) and `place.rs` (where) are pure and tested;
//! this file is the window glue.

mod cue;
mod menu;
mod place;
mod view;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use crate::core::pipeline::PipelineState;
use crate::core::settings::SettingsStore;
use crate::core::{spawn, Lock};
use cue::{Alert, Cue};
use place::{Anchor, Follow, Mon, Rect};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, LogicalPosition, Manager, PhysicalPosition, PhysicalSize, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};
use view::{
    Kind, Model, Options, Style, View, CARD_MAX, CARD_MIN, LIVE_DEFAULT, LIVE_MAX, LIVE_MIN,
    OPACITY_DEFAULT, SNAP_PCT,
};

const NAME: &str = "overlay";
/// Label of the move grid, a window over the overlay's monitor in move mode; a click on it ends the mode.
/// Created hidden with the overlay: built on demand it showed 0.6 s after the click (a new webview's first frame).
/// `module-` gives it the default capability (`module_call`).
const GRID: &str = "module-overlay-grid";
/// Rust to the overlay webview: the current `View`.
const VIEW_EVENT: &str = "overlay:view";
/// How often the overlay looks for the cursor on another monitor (and re-asserts
/// topmost) while a take records or the idle marker is on screen: one look a
/// second felt slow (the owner, 2026-11-23). While recording it rides on the level events
/// (40 a second) and costs a time comparison for all but one of ten.
const LOOK_EVERY: Duration = Duration::from_millis(250);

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
    /// Width of the plain card, dragged in move mode; `None` = fit the text.
    card_width: Option<u32>,
    /// Percent of a monitor's work area; `None` = bottom centre.
    anchor: Option<Anchor>,
    /// Percent, for every style; the idle marker shows at a fixed share of it (view.rs).
    opacity: u8,
    /// How something that needs the user is signalled (`cue.rs`).
    alert: Alert,
    /// The screen flash: `#rrggbb` (empty = the default amber) and its length in ms (`cue::FLASH_CHOICES`).
    flash_color: String,
    flash_ms: u32,
    /// A short beep when a take starts (rising) and ends (falling).
    tone: bool,
    /// The tone: volume in percent (10 to 100), pitch, length in ms (60 to 250); `cue::tone_script` clamps.
    tone_volume: u32,
    tone_pitch: cue::Pitch,
    tone_ms: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            style: Style::Card,
            show_idle: false,
            live_width: LIVE_DEFAULT,
            card_width: None,
            anchor: None,
            opacity: OPACITY_DEFAULT,
            alert: Alert::default(),
            flash_color: String::new(),
            flash_ms: cue::FLASH_MS,
            tone: true,
            tone_volume: cue::TONE_VOLUME,
            tone_pitch: cue::Pitch::default(),
            tone_ms: cue::TONE_MS,
        }
    }
}

enum Msg {
    Event(Event),
    /// Look where the cursor is (throttled, from level events).
    Check,
    MoveMode(bool),
    /// The page drags the window: `Some(true)` pointer down, `None` a step, `Some(false)` released.
    Drag(Option<bool>),
    /// The page resizes the card in move mode: width in logical px; `true` = the pointer was released.
    Width(u32, bool),
    /// A setting is being tuned: show a sample of it, with this opacity if given (saved later by the settings page).
    Preview(Kind, Option<u8>),
    /// Right-click at this point of the window (logical px): the quick menu; `None` = it closed.
    Menu(Option<(f64, f64)>),
    /// The settings page: give the chosen cue once, so it can be heard and seen.
    Alert,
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
/// A take is recording (the tone's edge: rising on entering, falling on leaving).
static RECORDING: AtomicBool = AtomicBool::new(false);

/// The recording tone, played by the grid window's page (hidden, never focused): the script is queued, nothing waits.
fn tone(ctx: &ModuleContext, rising: bool) {
    let c = read_config(&ctx.settings).0;
    let grid = ctx.app.as_ref().and_then(|a| a.get_webview_window(GRID));
    if let Some(g) = grid {
        let _ = g.eval(cue::tone_script(
            rising,
            c.tone_volume,
            c.tone_pitch,
            c.tone_ms,
        ));
    }
}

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
        let window =
            ensure_window(&app, NAME).map_err(|e| format!("cannot create the window: {e}"))?;
        let grid = ensure_window(&app, GRID).inspect_err(|e| log::warn!("overlay: no grid: {e}"));
        // Every menu event reaches this (the tray's too): only the quick menu's own ids do anything.
        window.on_menu_event(|w, e| {
            if e.id() == menu::MOVE {
                send(Msg::MoveMode(true));
            }
            let app = w.app_handle().clone();
            menu::pick(e.id().as_ref(), |patch| {
                let _ = spawn("overlay-menu", move || {
                    let core = app.state::<Arc<crate::app::Core>>();
                    let done = crate::app::update_settings(app.clone(), core, patch);
                    if let Err(e) = tauri::async_runtime::block_on(done) {
                        log::warn!("overlay: quick setting refused: {e:?}");
                    }
                });
            });
        });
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
            mons: Vec::new(),
            cur_mon: None,
            look_at: None,
            grid: grid.ok(),
            grid_on: None,
            tint_last: None,
            tint_until: None,
            grab: None,
        };
        spawn("overlay", move || worker.run(rx)).map_err(|e| e.to_string())
    }

    fn on_event(&self, ctx: &ModuleContext, event: &Event) {
        // Level (40 per second) goes to the webview on the shared event channel; the
        // model does not need it, but it paces the cursor look while recording.
        // Partial text (a few per second) is the live preview.
        let now = Instant::now();
        if let Event::StateChanged { state } = event {
            let rec = *state == PipelineState::Recording;
            if RECORDING.swap(rec, Ordering::Relaxed) != rec && read_config(&ctx.settings).0.tone {
                tone(ctx, rec);
            }
        }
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
                | Event::TextReady { .. }
                | Event::PasteHeld { .. }
                | Event::PendingPaste { .. }
                | Event::PendingEnded { .. }
                | Event::Partial { .. }
                | Event::SettingsChanged
        ) {
            send(Msg::Event(event.clone()));
        }
    }

    fn command(&self, ctx: &ModuleContext, method: &str, args: Value) -> Result<Value, String> {
        // What the page asks of the worker; the test hooks answer here and send nothing.
        let msg = match method {
            "get_view" => {
                let view = VIEW.locked().clone().unwrap_or_else(View::hidden);
                return Ok(serde_json::to_value(view).unwrap_or(Value::Null));
            }
            "drag" => Some(Msg::Drag(args["phase"].as_bool())),
            "width" => args["width"]
                .as_u64()
                .map(|w| Msg::Width(w.min(9999) as u32, args["done"] == true)),
            // Right-click on the overlay: the page says where, the menu and its changes stay in Rust.
            "menu" => {
                let at = |k: &str| args[k].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0);
                Some(Msg::Menu(Some((at("x"), at("y")))))
            }
            // A click on an error: the settings at About, where the last error sits with its fix
            // (the page shows Setup instead while setup is incomplete).
            "settings" => {
                if let Some(app) = &ctx.app {
                    crate::app::open_settings_at(app, "about");
                }
                None
            }
            "move_mode" => {
                let on = args.get("on").and_then(Value::as_bool).unwrap_or(true);
                Some(Msg::MoveMode(on))
            }
            // The settings page while a slider or colour moves: a sample for a second, no move mode.
            // `what` "pulse": refining; "alert": the attention cue (sound, screen); otherwise a take (with live text
            // when that is on), at `opacity` if given.
            "preview" if args["what"] == "alert" => Some(Msg::Alert),
            "preview" if args["what"] == "tone" => {
                tone(ctx, true);
                None
            }
            "preview" => {
                let kind = if args["what"] == "pulse" {
                    Kind::Refining
                } else {
                    Kind::Recording
                };
                let opacity = args["opacity"].as_u64().map(|v| v.min(100) as u8);
                Some(Msg::Preview(kind, opacity))
            }
            // Test hooks, off unless TFL_OVERLAY_TEST is set. `inject`: publish an
            // event as if the core had, to see every state without pressing keys.
            // `cursor`: pretend the mouse is at {x, y} (physical px); null = the real one.
            "inject" if test_hooks() => {
                let event = parse_event(&args).ok_or("unknown event")?;
                ctx.bus.publish(event);
                None
            }
            "cursor" if test_hooks() => {
                let at = |k: &str| args.get(k).and_then(Value::as_f64);
                *TEST_CURSOR.locked() = at("x").zip(at("y"));
                None
            }
            _ => return Err(format!("overlay: unknown method '{method}'")),
        };
        if let Some(m) = msg {
            send(m);
        }
        Ok(Value::Null)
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
    crate::core::dev_env("TFL_OVERLAY_TEST").is_some()
}

/// The module's settings and whether the live transcript module is on.
fn read_config(settings: &SettingsStore) -> (Config, bool) {
    let s = settings.get();
    (
        s.module_config(NAME),
        s.module_enabled("live_transcript", false),
    )
}

/// A fresh overlay (or grid) window, created hidden. One that is still around (switched
/// off and on again within a moment) is destroyed first: it may already be on
/// its way out, and the label must be free for the new one.
fn ensure_window(app: &AppHandle, label: &str) -> tauri::Result<WebviewWindow> {
    if let Some(old) = app.get_webview_window(label) {
        let _ = old.destroy();
        for _ in 0..100 {
            if app.get_webview_window(label).is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    bare_window(app, label)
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

struct Worker {
    app: AppHandle,
    window: WebviewWindow,
    settings: Arc<SettingsStore>,
    cfg: Config,
    /// The live transcript module is on.
    live: bool,
    model: Model,
    shown: View,
    /// Monitors as last read; read again when the overlay appears or the cursor is on none of them.
    mons: Vec<Mon>,
    /// Name of the monitor the window is on.
    cur_mon: Option<String>,
    /// Next look at the cursor, only while the idle marker is shown.
    look_at: Option<Instant>,
    /// While the page drags the window: the cursor's offset from the window's top-left, physical px.
    grab: Option<(i32, i32)>,
    /// The move grid window, hidden outside move mode.
    grid: Option<WebviewWindow>,
    /// Move mode: the monitor the grid covers.
    grid_on: Option<String>,
    /// The grid window doubles as the screen flash: when the last one began, and when the window goes again (also after move mode).
    tint_last: Option<Instant>,
    tint_until: Option<Instant>,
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
        self.refresh();
        loop {
            let next = [self.model.deadline(), self.look_at, self.tint_until]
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
                    let _ = self.grid.take().map(|g| g.destroy());
                    return;
                }
            }
            self.model.tick(now);
            if self.tint_until.is_some_and(|t| t <= now) {
                self.tint_until = None;
                self.end_tint();
            }
            if self.look_at.is_some_and(|t| t <= now) {
                self.look_at = None;
                self.follow_tick();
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
                self.model.set_options(options(&self.cfg, self.live));
            }
            Msg::Event(e) => {
                // Before the model sees it: whether a dictation waits changes what the event means.
                let cue = cue::cue_for(self.cfg.alert, &e, self.model.waiting());
                self.give(cue, now);
                self.model.on_event(&e, now);
            }
            Msg::Alert => self.give(self.cfg.alert.cue(), now),
            Msg::Check => self.follow_tick(),
            Msg::MoveMode(on) => self.model.set_move_mode(on),
            Msg::Drag(phase) => self.drag(phase),
            Msg::Width(w, done) => self.set_width(w, done),
            Msg::Preview(kind, opacity) => self.model.preview(kind, opacity, now),
            Msg::Menu(Some(at)) => self.open_menu(at),
            Msg::Menu(None) => self.model.set_menu(false),
            Msg::Stop => return false,
        }
        true
    }

    /// The parts of a cue that are not the view's: the system sound, and the screen flash. The bar flash is
    /// `View::alert`. The flash is the move grid's window over the whole monitor with the cursor, click-through,
    /// shown for one decay (`cue.rs`) and hidden again; the page plays it. It cannot show over an exclusive
    /// fullscreen game; the sound does. Not in move mode (the grid is in use) and at most one a second.
    fn give(&mut self, cue: Cue, now: Instant) {
        if cue.sound {
            crate::core::platform::limit_cue();
        }
        let Some(grid) = self.grid.clone().filter(|_| cue.screen) else {
            return;
        };
        if self.grid_on.is_some() || !throttle(&mut self.tint_last, now, cue::FLASH_GAP) {
            return;
        }
        self.refresh_monitors();
        let at = self.cursor();
        let Some(m) = place::pick(at, self.cur_mon.as_deref(), &self.mons) else {
            return;
        };
        let b = m.bounds;
        let _ = grid.set_ignore_cursor_events(true);
        let _ = grid.set_position(PhysicalPosition::new(b.x, b.y));
        let _ = grid.set_size(PhysicalSize::new(b.w as u32, b.h as u32));
        let _ = grid.eval(cue::flash_script(&self.cfg.flash_color, self.cfg.flash_ms)); // before it shows: no leftover frame
        let _ = grid.show();
        pin(&grid);
        pin(&self.window); // the overlay stays above the tint
        self.tint_until = Some(now + cue::hide_after(self.cfg.flash_ms));
    }

    /// The screen flash is over: the window goes, unless move mode took it over meanwhile.
    fn end_tint(&mut self) {
        if let Some(grid) = self.grid.as_ref().filter(|_| self.grid_on.is_none()) {
            let _ = grid.hide();
        }
    }

    /// Show what the model says, if that changed.
    fn refresh(&mut self) {
        let v = self.model.view();
        if v == self.shown {
            return;
        }
        if !v.interactive {
            self.grab = None; // a pointer still held on the page must not move what is not draggable now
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
            let _ = self.app.emit_to(NAME, VIEW_EVENT, &v);
        }
        *VIEW.locked() = Some(v.clone());
        self.shown = v;
        self.sync_grid();
    }

    /// The window follows the cursor while the page holds the pointer, held on the centre line near it
    /// (`snap_x`). Windows' own move loop showed only an outline with "show window contents while
    /// dragging" off (R6). The position is stored at the drop and nowhere else: a move by the system
    /// (monitor off, resolution, RDP) is not the user's and must not become the anchor.
    fn drag(&mut self, phase: Option<bool>) {
        if !self.shown.interactive {
            self.grab = None;
            return;
        }
        if phase == Some(false) {
            if self.grab.take().is_some() {
                self.save_anchor();
            }
            return;
        }
        let Some((cx, cy)) = self
            .cursor()
            .map(|(x, y)| (x.round() as i32, y.round() as i32))
        else {
            return;
        };
        if phase == Some(true) {
            self.refresh_monitors(); // one may have come or gone since the overlay appeared
            if let Ok(p) = self.window.outer_position() {
                self.grab = Some((cx - p.x, cy - p.y));
            }
        } else if let Some((gx, gy)) = self.grab {
            let (x, y) = (cx - gx, cy - gy);
            let snapped = place::snap_x(x, y, self.shown.origin, &self.mons, SNAP_PCT);
            let _ = self
                .window
                .set_position(PhysicalPosition::new(snapped.unwrap_or(x), y));
            if self.shown.kind == Kind::Move {
                self.model.set_centred(snapped.is_some());
                self.sync_grid();
            }
        }
    }

    /// The quick menu at `at` (logical px in the window), only where the overlay takes clicks. The card shows
    /// at full opacity until it closes. Native: always opaque, closed by Esc or a click elsewhere.
    fn open_menu(&mut self, (x, y): (f64, f64)) {
        if !self.shown.interactive {
            return;
        }
        let menu = match menu::build(&self.app, &self.settings.get()) {
            Ok(m) => m,
            Err(e) => return log::warn!("overlay: no menu: {e}"),
        };
        self.model.set_menu(true);
        self.refresh();
        let at = LogicalPosition::new(x.clamp(0.0, self.shown.w), y.clamp(0.0, self.shown.h));
        let window = self.window.clone();
        // The popup blocks until it closes: not on this thread, which keeps drawing takes meanwhile.
        let _ = spawn("overlay-menu", move || {
            menu::show(&window, &menu, at);
            send(Msg::Menu(None));
        });
    }

    /// Move mode: the grid over the work area of the monitor the overlay is on, under the overlay;
    /// it follows the overlay to another monitor. Shown when move mode starts, hidden after.
    fn sync_grid(&mut self) {
        let Some(grid) = &self.grid else { return };
        if self.shown.kind != Kind::Move {
            // The lines go first, the window a moment later (`end_tint`): it is never shown again with them on.
            if self.grid_on.take().is_some() {
                let _ = grid.set_ignore_cursor_events(true);
                let _ = grid.eval(cue::GRID_OFF);
                self.tint_until = Some(Instant::now() + Duration::from_millis(100));
            }
            return;
        }
        let pos = self.window.outer_position().ok();
        let Some((m, ..)) =
            pos.and_then(|p| place::holder(p.x, p.y, self.shown.origin, &self.mons))
        else {
            return;
        };
        if self.grid_on.as_ref() == Some(&m.name) {
            return;
        }
        let a = place::area(m);
        let _ = grid.set_ignore_cursor_events(false); // the screen flash let the clicks through
        let _ = grid.eval(cue::GRID_ON);
        let _ = grid.set_position(PhysicalPosition::new(a.x, a.y));
        let _ = grid.set_size(PhysicalSize::new(a.w as u32, a.h as u32));
        let _ = grid.show();
        pin(grid);
        pin(&self.window); // the overlay above its grid
        self.grid_on = Some(m.name.clone());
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
    fn follow_tick(&mut self) {
        if !self.shown.visible() {
            return;
        }
        pin(&self.window);
        if self.shown.kind == Kind::Move || self.grab.is_some() {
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
        let _ = self
            .window
            .set_size(PhysicalSize::new(t.w as u32, t.h as u32));
        self.cur_mon = Some(t.monitor);
        pin(&self.window);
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
        let rect = |p: &PhysicalPosition<i32>, s: &PhysicalSize<u32>| Rect {
            x: p.x,
            y: p.y,
            w: s.width as i32,
            h: s.height as i32,
        };
        list.iter()
            .map(|m| {
                let name = m.name().cloned().unwrap_or_default();
                let wa = m.work_area();
                Mon {
                    bounds: rect(m.position(), m.size()),
                    work: rect(&wa.position, &wa.size),
                    scale: m.scale_factor(),
                    primary: primary.as_ref() == Some(&name),
                    name,
                }
            })
            .collect()
    }

    /// The user dropped the window: store where, as a share of the monitor under it.
    fn save_anchor(&mut self) {
        let Ok(pos) = self.window.outer_position() else {
            return;
        };
        // Move mode stays until "Done": a drop ending it hid the overlay in the moment it snapped (R6).
        if let Some(a) = place::to_anchor(pos.x, pos.y, self.shown.origin, &self.mons) {
            // Near the middle: exactly the middle (the drag already held the window there, `drag`).
            let (a, snapped) = place::snap_centre(a, SNAP_PCT);
            self.store(json!({ "anchor": a }));
            self.cfg.anchor = Some(a);
            if snapped {
                let v = self.shown.clone();
                self.place(&v);
            }
        }
    }

    /// The card's width, as the page's edge drag asks (move mode, own drag: the native sizing border showed only an
    /// outline). The window is placed again with its centre on the anchor, so it grows and shrinks to both sides;
    /// stored when the pointer is released.
    fn set_width(&mut self, width: u32, done: bool) {
        if self.shown.kind != Kind::Move || self.shown.style != Style::Card {
            return;
        }
        let (min, max) = width_range(self.shown.lines);
        let width = width.clamp(min, max);
        let key = if self.shown.lines > 0 {
            self.cfg.live_width = width;
            "live_width"
        } else {
            self.cfg.card_width = Some(width);
            "card_width"
        };
        if done {
            self.store(json!({ key: width }));
        }
        self.model.set_options(options(&self.cfg, self.live));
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
    Options::new(cfg.show_idle, cfg.style, live, cfg.live_width)
        .with_opacity(cfg.opacity)
        .with_card_width(cfg.card_width)
        .with_alert(cfg.alert)
}

/// How narrow and wide the card may be dragged: the live card (lines of text) or the plain one.
fn width_range(lines: u8) -> (u32, u32) {
    if lines > 0 {
        (LIVE_MIN, LIVE_MAX)
    } else {
        (CARD_MIN, CARD_MAX)
    }
}

/// Out of Alt+Tab, and on top of every other window, topmost ones included, without taking
/// focus. Called after every show and placement and on every look: tao rewrites the extended
/// style when it shows the window or changes what clicks pass through (the tool window bit was
/// lost for the interactive card), and a topmost window that was raised later (a video player,
/// a borderless game, another tool's overlay) sits above ours until we ask again.
fn pin(window: &WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        pin_hwnd(hwnd.0 as isize);
    }
}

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
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
    }
}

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
        "text_ready" => Event::TextReady {
            text: text("text")?,
            duration_ms: 0,
        },
        "paste_held" => Event::PasteHeld {
            hotkey: text("hotkey")?,
        },
        // `secs`: how long the wait still lasts.
        "pending_paste" => Event::PendingPaste {
            until_ms: crate::core::unix_ms() + v.get("secs")?.as_u64()? * 1000,
        },
        "pending_ended" => Event::PendingEnded {
            reason: text("reason")?,
            window: text("window"),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test hooks follow `core::dev_env` like every other `TFL_*`
    /// variable: an empty value is no value (and a build for others has none).
    #[test]
    fn test_hooks_follow_dev_env() {
        std::env::remove_var("TFL_OVERLAY_TEST");
        assert!(!test_hooks());
        std::env::set_var("TFL_OVERLAY_TEST", " ");
        assert!(!test_hooks());
        std::env::set_var("TFL_OVERLAY_TEST", "1");
        assert!(test_hooks());
        std::env::remove_var("TFL_OVERLAY_TEST");
    }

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
        assert_eq!(c.alert, Alert::Bar, "the default is today's bar flash");
        assert!(c.tone, "the recording tone is on by default");
        let t: Config =
            crate::core::settings::tolerant_from_value(Config::default(), &json!({"tone": false}));
        assert!(!t.tone);
        assert_eq!(
            (c.tone_volume, c.tone_pitch, c.tone_ms),
            (30, cue::Pitch::Mid, 100),
            "the tone defaults are the old fixed beep"
        );
        let p: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"tone_volume": 60, "tone_pitch": "high", "tone_ms": 200}),
        );
        assert_eq!(
            (p.tone_volume, p.tone_pitch, p.tone_ms),
            (60, cue::Pitch::High, 200)
        );
        let a: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"alert": "screen_sound"}),
        );
        assert_eq!(options(&a, false).alert, Alert::ScreenSound);
        let a: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"alert": "loud"}),
        );
        assert_eq!(a.alert, Alert::Bar, "an unknown choice keeps the default");
        assert_eq!(
            (c.flash_color.as_str(), c.flash_ms),
            ("", 150),
            "amber, 150 ms"
        );
        let f: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"flash_color": "#ffffff", "flash_ms": 400}),
        );
        assert_eq!((f.flash_color.as_str(), f.flash_ms), ("#ffffff", 400));
        let f: Config = crate::core::settings::tolerant_from_value(
            Config::default(),
            &json!({"flash_color": 7, "flash_ms": "long"}),
        );
        assert_eq!(
            (f.flash_color.as_str(), f.flash_ms),
            ("", 150),
            "wrong types keep the defaults"
        );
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
        assert_eq!(
            c.card_width, None,
            "the plain card fits its text until dragged"
        );
        let w = |v: Value| {
            options(
                &crate::core::settings::tolerant_from_value(Config::default(), &v),
                false,
            )
            .card_width
        };
        assert_eq!(w(json!({"card_width": 9000})), Some(CARD_MAX));
        assert_eq!(w(json!({"card_width": 3})), Some(CARD_MIN));
        assert_eq!(w(json!({"card_width": 300})), Some(300));
        assert_eq!(w(json!({"card_width": "wide"})), None);
        assert_eq!(width_range(0), (CARD_MIN, CARD_MAX), "plain card");
        assert_eq!(width_range(2), (LIVE_MIN, LIVE_MAX), "live card");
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
