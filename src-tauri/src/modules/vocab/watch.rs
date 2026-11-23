//! Win32 part of learning: one short window after a paste. A low-level
//! keyboard hook reports only THAT a key went down in the pasted-into window
//! (Enter is the one key told apart); UI Automation reads the focused field
//! after each typing pause and once at the end. Outside the window nothing
//! runs: both threads and the hook end with it. Password fields are never
//! read. Injected input (our own Ctrl+V, other tools) is ignored.
//!
//! Stays in the module on purpose (wave 3c review): the hook and UI
//! Automation serve only this learning window, need the `windows` crate
//! (COM), which the core must not pull into `--no-default-features`, and
//! work on the module's own `Obs` type. The generic part, "which window has
//! the focus", is `core::platform::foreground_window`.

use super::learn::Obs;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A typing pause this long takes a snapshot of the field: some apps clear
/// their input the moment Enter is pressed.
const PAUSE: Duration = Duration::from_millis(400);
/// The window ends this long after the paste or the last key in the target...
pub const IDLE: Duration = Duration::from_secs(20);
/// ...and never lasts longer than this.
const LONGEST: Duration = Duration::from_secs(120);
/// Fields up to this size are read whole; larger ones (code editors) by the caret line.
const SMALL_FIELD: i32 = 4_000;
const MAX_FIELD_CHARS: usize = 20_000;

/// Hooks installed right now (0 outside a window); the tests check that none leaks.
pub static HOOKS: AtomicUsize = AtomicUsize::new(0);

enum Signal {
    Key,
    Enter,
    End(bool),
}

pub struct Window {
    tx: Sender<Signal>,
}

impl Window {
    /// End now. `learn` false drops what the window saw.
    pub fn end(&self, learn: bool) {
        let _ = self.tx.send(Signal::End(learn));
    }
}

thread_local! {
    static HOOK_TX: RefCell<Option<Sender<Signal>>> = const { RefCell::new(None) };
    static TARGET: Cell<isize> = const { Cell::new(0) };
    static SHIFT: Cell<bool> = const { Cell::new(false) };
}

/// The foreground window, unless it is ours or there is none (core platform).
use crate::core::platform::foreground_window as foreground;

/// Open a window on `target` (the window the paste went to, from the
/// `pasted` event), else on the current foreground window. `done` gets what
/// was seen and why the window ended; it is not called when the window is
/// dropped.
pub fn start(
    target: Option<isize>,
    done: impl FnOnce(Vec<Obs>, &'static str) + Send + 'static,
) -> Option<Window> {
    let target = target.or_else(foreground)?;
    start_on(target, IDLE, done)
}

fn start_on(
    target: isize,
    idle: Duration,
    done: impl FnOnce(Vec<Obs>, &'static str) + Send + 'static,
) -> Option<Window> {
    let (tx, rx) = channel();
    let hook_tx = tx.clone();
    std::thread::Builder::new()
        .name("vocab-watch".into())
        .spawn(move || run(target, idle, hook_tx, rx, done))
        .map_err(|e| log::warn!("vocab: no watch thread: {e}"))
        .ok()?;
    Some(Window { tx })
}

fn run(
    target: isize,
    idle: Duration,
    hook_tx: Sender<Signal>,
    rx: Receiver<Signal>,
    done: impl FnOnce(Vec<Obs>, &'static str),
) {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let ui: Option<IUIAutomation> =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| log::warn!("vocab: UI Automation unavailable: {e}"))
            .ok();
    let hook = install_hook(hook_tx, target);
    let start = Instant::now();
    let (mut last, mut due, mut obs) = (start, None::<Instant>, Vec::new());
    let outcome = loop {
        let end = (last + idle).min(start + LONGEST);
        let wake = due.map_or(end, |d| d.min(end));
        match rx.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(Signal::Key) => {
                obs.push(Obs::Key);
                last = Instant::now();
                due = Some(last + PAUSE);
            }
            Ok(Signal::Enter) => break Some("enter"),
            Ok(Signal::End(true)) => break Some("next dictation"),
            Ok(Signal::End(false)) | Err(RecvTimeoutError::Disconnected) => break None,
            Err(RecvTimeoutError::Timeout) => {
                if due.is_some_and(|d| Instant::now() >= d) {
                    due = None;
                    if foreground() == Some(target) {
                        if let Some(t) = read(ui.as_ref()) {
                            obs.push(Obs::Snapshot(t));
                        }
                    }
                }
                if Instant::now() >= end {
                    break Some("timeout");
                }
            }
        }
    };
    drop(hook);
    if let Some(reason) = outcome {
        let last_read = (foreground() == Some(target))
            .then(|| read(ui.as_ref()))
            .flatten();
        obs.push(Obs::Final(last_read));
        drop(ui);
        unsafe { CoUninitialize() };
        done(obs, reason);
    } else {
        drop(ui);
        unsafe { CoUninitialize() };
    }
}

/// The hook thread. Dropping it ends the thread and with it the hook, also
/// when the watch thread unwinds.
struct HookThread {
    tid: u32,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for HookThread {
    fn drop(&mut self) {
        let _ = unsafe { PostThreadMessageW(self.tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// An installed hook; removed and counted down when it goes out of scope, on
/// every path of the hook thread (a panic included).
struct Installed(HHOOK);

impl Installed {
    fn new(hook: HHOOK) -> Self {
        HOOKS.fetch_add(1, Ordering::SeqCst);
        Self(hook)
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
        HOOKS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How long the watch thread waits for the hook thread to say it is ready.
const READY_WAIT: Duration = Duration::from_secs(2);

fn install_hook(tx: Sender<Signal>, target: isize) -> Option<HookThread> {
    install_hook_within(tx, target, READY_WAIT)
}

/// Hook thread: installs the hook, pumps messages until WM_QUIT, removes it.
/// When it is not ready within `wait` (a slow start under load), the caller
/// gives up: it raises `abandoned`, and the thread, whenever it gets that far,
/// removes its hook and ends instead of pumping for ever. The caller waits for
/// that, so no hook outlives a window.
fn install_hook_within(tx: Sender<Signal>, target: isize, wait: Duration) -> Option<HookThread> {
    let (ready_tx, ready_rx) = channel();
    let abandoned = Arc::new(AtomicBool::new(false));
    let gave_up = abandoned.clone();
    let handle = std::thread::Builder::new()
        .name("vocab-hook".into())
        .spawn(move || unsafe {
            let mut msg = MSG::default();
            // Create the message queue before anyone posts WM_QUIT to it.
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            HOOK_TX.with(|c| *c.borrow_mut() = Some(tx));
            TARGET.set(target);
            let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), None, 0) {
                Ok(h) => Installed::new(h),
                Err(e) => {
                    log::warn!("vocab: keyboard hook refused ({e}); the window only reads the field at its end");
                    let _ = ready_tx.send(None);
                    return;
                }
            };
            // The caller gave up on us (the flag is read after the message went
            // out, so one of the two reaches us): leave, the guard unhooks.
            if ready_tx.send(Some(GetCurrentThreadId())).is_err() || gave_up.load(Ordering::SeqCst) {
                return;
            }
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
            drop(hook);
        })
        .ok()?;
    match ready_rx.recv_timeout(wait) {
        Ok(Some(tid)) => Some(HookThread {
            tid,
            handle: Some(handle),
        }),
        Ok(None) => {
            let _ = handle.join();
            None
        }
        Err(_) => {
            abandoned.store(true, Ordering::SeqCst);
            // Ready just now: the thread pumps, WM_QUIT ends it. Not yet: it
            // sees the flag after it said so and leaves. Either way it ends.
            match ready_rx.try_recv() {
                Ok(Some(tid)) => drop(HookThread {
                    tid,
                    handle: Some(handle),
                }),
                _ => {
                    let _ = handle.join();
                }
            }
            None
        }
    }
}

/// Keeps no key: only "a key", "Enter" or nothing goes to the watch thread.
unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let k = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        let msg = w.0 as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let vk = k.vkCode;
        if matches!(vk, 0x10 | 0xA0 | 0xA1) && (down || msg == WM_KEYUP || msg == WM_SYSKEYUP) {
            SHIFT.set(down);
        }
        let injected = k.flags.0 & LLKHF_INJECTED.0 != 0;
        // Bare modifiers (Shift, Ctrl, Alt, Win) are not edits.
        let modifier = matches!(vk, 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C);
        if down
            && !injected
            && !modifier
            && unsafe { GetForegroundWindow() }.0 as isize == TARGET.get()
        {
            let signal = if vk == 0x0D && !SHIFT.get() {
                Signal::Enter
            } else {
                Signal::Key
            };
            HOOK_TX.with(|c| {
                if let Some(tx) = c.borrow().as_ref() {
                    let _ = tx.send(signal);
                }
            });
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// Text of the focused field, or of the editable parent a few levels up
/// (Chromium focuses a child without text patterns). Never a password field.
fn read(ui: Option<&IUIAutomation>) -> Option<String> {
    let ui = ui?;
    unsafe {
        let walker = ui.ControlViewWalker().ok()?;
        let mut el = ui.GetFocusedElement().ok()?;
        for _ in 0..4 {
            // Unknown counts as password: privacy first.
            if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true) {
                return None;
            }
            if let Some(t) = text_of(&el) {
                return Some(t.chars().take(MAX_FIELD_CHARS).collect());
            }
            el = walker.GetParentElement(&el).ok()?;
        }
    }
    None
}

unsafe fn text_of(el: &IUIAutomationElement) -> Option<String> {
    unsafe {
        if let Ok(v) = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
            let s = v.CurrentValue().map(|b| b.to_string()).unwrap_or_default();
            if !s.is_empty() {
                return Some(s);
            }
        }
        let tp = el
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .ok()?;
        if let Ok(b) = tp.DocumentRange().and_then(|r| r.GetText(SMALL_FIELD + 1)) {
            let s = b.to_string();
            if !s.is_empty() && s.chars().count() <= SMALL_FIELD as usize {
                return Some(s);
            }
        }
        let range = tp.GetSelection().ok()?.GetElement(0).ok()?;
        range.ExpandToEnclosingUnit(TextUnit_Line).ok()?;
        let s = range.GetText(-1).ok()?.to_string();
        (!s.is_empty()).then_some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;
    use std::sync::Mutex;

    /// The tests count HOOKS.
    static SERIAL: Mutex<()> = Mutex::new(());

    /// The real hook and UI Automation, from a test process: a window opens,
    /// installs its hook, ends by itself after the idle time, and leaves no
    /// hook behind. A test process has no foreground window of its own, so
    /// it watches a made-up target and the final read is `None`.
    #[test]
    fn window_installs_and_removes_its_hook() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(HOOKS.load(Ordering::SeqCst), 0, "nothing before");
        let (tx, rx) = sync_channel(1);
        let t = Instant::now();
        let w = start_on(-7, Duration::from_millis(300), move |obs, reason| {
            let _ = tx.send((obs, reason));
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let during = HOOKS.load(Ordering::SeqCst);
        let (obs, reason) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(reason, "timeout");
        assert_eq!(obs, vec![Obs::Final(None)]);
        assert!(t.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            HOOKS.load(Ordering::SeqCst),
            0,
            "hook removed with the window"
        );
        println!(
            "hooks during the window: {during}, window took {:?}",
            t.elapsed()
        );
        drop(w);
    }

    #[test]
    fn dropped_window_reports_nothing() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (tx, rx) = sync_channel(1);
        let w = start_on(-8, Duration::from_secs(10), move |obs, reason| {
            let _ = tx.send((obs, reason));
        })
        .unwrap();
        w.end(false);
        assert!(
            rx.recv_timeout(Duration::from_secs(1)).is_err(),
            "no callback"
        );
        assert_eq!(HOOKS.load(Ordering::SeqCst), 0, "hook removed");
    }

    /// A hook thread that is not ready in time (here: no time at all) must
    /// not leave its hook behind, however the race falls.
    #[test]
    fn a_late_hook_thread_removes_its_hook() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        for _ in 0..20 {
            let (tx, _rx) = channel();
            let late = install_hook_within(tx, -9, Duration::ZERO);
            // Some: it made it; dropping ends it. None: it must be gone already.
            drop(late);
            assert_eq!(HOOKS.load(Ordering::SeqCst), 0, "a hook is still installed");
        }
    }

    #[test]
    fn the_hook_is_removed_when_its_thread_panics() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let r = std::thread::spawn(|| unsafe {
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), None, 0).unwrap();
            let _installed = Installed::new(h);
            assert_eq!(HOOKS.load(Ordering::SeqCst), 1);
            panic!("test: the hook thread fails");
        })
        .join();
        assert!(r.is_err());
        assert_eq!(HOOKS.load(Ordering::SeqCst), 0);
    }
}
