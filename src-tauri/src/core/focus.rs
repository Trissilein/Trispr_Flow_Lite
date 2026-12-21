//! Is the focused element a text field? Asked before a paste and while a dictation waits for one
//! (`pending`). Measured on this PC 2026-11-28 (docs/ARCHITECTURE.md, "Paste when no text field has focus"):
//! `GetFocusedElementBuildCache` with seven cached properties takes about 1.6 ms; the caret is no use
//! (Chromium and Electron report none); `FindFirst` on a subtree is never used (up to seconds).
//!
//! The answer is a hint, never a gate: only `NotText` stops a paste. Everything the tree cannot say
//! (games, Qt, custom controls, a timeout) is `Unknown` and pastes as before. Reads the type, the patterns and
//! the password flag, never a value.

use crate::core::{spawn, Lock};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the focus is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Field {
    Text,
    Password,
    /// A button, list, menu, desktop, read-only page: Ctrl+V would go nowhere.
    NotText,
    #[default]
    Unknown,
}

/// What `classify` looks at: cached UI Automation properties of the focused element.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Props {
    /// `UIA_*ControlTypeId`.
    pub control: i32,
    pub framework: String,
    pub password: bool,
    pub read_only: Option<bool>,
    pub text: bool,
    pub text_edit: bool,
}

const COMBO: i32 = 50003;
const EDIT: i32 = 50004;
const DOCUMENT: i32 = 50030;
/// Button, CheckBox, Hyperlink, Image, ListItem, List, Menu, MenuItem, ScrollBar, Slider, RadioButton, Tab,
/// TabItem, Tree, TreeItem, SplitButton, DataItem, Table, TitleBar, ToolBar.
const NOT_TEXT: [i32; 20] = [
    50000, 50002, 50005, 50006, 50007, 50008, 50009, 50011, 50013, 50014, 50015, 50018, 50019,
    50021, 50023, 50024, 50029, 50031, 50036, 50037,
];
/// Desktop and taskbar windows: the element there is a pane or list without a type that says "not text".
const SHELL: [&str; 4] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
];

/// `None` is no element (UI Automation had nothing); `own`: it belongs to this app, which never takes a paste.
/// Desktop and taskbar are `NotText` even without an element.
pub fn classify(p: Option<&Props>, fg_class: &str, own: bool) -> Field {
    let Some(p) = p.filter(|_| !own) else {
        return [Field::Unknown, Field::NotText][usize::from(SHELL.contains(&fg_class))];
    };
    let writable = p.read_only != Some(true);
    match p.control {
        _ if p.password => Field::Password,
        EDIT if writable => Field::Text,
        EDIT => Field::NotText,
        _ if p.text_edit && writable => Field::Text,
        DOCUMENT if !writable => Field::NotText,
        DOCUMENT | COMBO if p.text => Field::Text,
        c if NOT_TEXT.contains(&c) || SHELL.contains(&fg_class) => Field::NotText,
        _ => Field::Unknown,
    }
}

impl Props {
    /// Chromium reports its tree late: the first reading after a focus change may still be empty.
    pub fn chromium(&self) -> bool {
        self.framework == "Chrome"
    }
}

/// A thread that answers "which field has the focus" questions one at a time. A question not answered within
/// `limit` (the program is hung, the thread is still busy with an earlier one) is `Unknown`; the late
/// answer goes into a closed channel.
struct Asker {
    tx: Mutex<Sender<Sender<Field>>>,
    limit: Duration,
}

impl Asker {
    /// `make` runs on the new thread and returns what answers (COM objects must not leave their thread).
    fn start<R: FnMut() -> Field>(
        limit: Duration,
        make: impl FnOnce() -> R + Send + 'static,
    ) -> Option<Self> {
        let (tx, rx) = channel::<Sender<Field>>();
        spawn("focus", move || {
            let mut read = make();
            for reply in rx {
                let _ = reply.send(read());
            }
        })
        .ok()?;
        Some(Self {
            tx: Mutex::new(tx),
            limit,
        })
    }

    fn ask(&self) -> Field {
        let (reply, answer) = channel();
        if self.tx.locked().send(reply).is_err() {
            return Field::Unknown;
        }
        answer.recv_timeout(self.limit).unwrap_or(Field::Unknown)
    }
}

#[cfg(test)]
use win::Ui;
pub use win::{field_now, foreground_title, watch, Watch};

/// The Windows side. (The app is Windows-only; `core::platform` is too.)
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::sync::atomic::Ordering;
    use std::sync::OnceLock;
    use windows::core::BSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// A hung program must not hold a paste: UI Automation gives up after this, and so do we a bit earlier.
    const UIA_TIMEOUT_MS: u32 = 250;
    const ASK_TIMEOUT: Duration = Duration::from_millis(150);
    /// Chromium needs a moment after the focus event before its tree names the field.
    const CHROMIUM_RETRY: Duration = Duration::from_millis(80);

    /// A focus watcher (`watch`) that ends when it is dropped.
    pub struct Watch(u32, Arc<AtomicBool>);

    impl Drop for Watch {
        fn drop(&mut self) {
            stop(self.0, &self.1);
        }
    }

    pub struct Ui {
        auto: IUIAutomation2,
        req: IUIAutomationCacheRequest,
    }

    fn flag(v: windows::core::Result<VARIANT>) -> Option<bool> {
        bool::try_from(&v.ok()?).ok()
    }

    impl Ui {
        /// On a thread that called `CoInitializeEx` (multithreaded: no message pump needed for the answers).
        pub fn new() -> Option<Ui> {
            unsafe {
                let auto: IUIAutomation2 =
                    CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
                let _ = auto.SetConnectionTimeout(UIA_TIMEOUT_MS);
                let _ = auto.SetTransactionTimeout(UIA_TIMEOUT_MS);
                let req = auto.CreateCacheRequest().ok()?;
                for p in [
                    UIA_ControlTypePropertyId,
                    UIA_FrameworkIdPropertyId,
                    UIA_ProcessIdPropertyId,
                    UIA_IsPasswordPropertyId,
                    UIA_ValueIsReadOnlyPropertyId,
                    UIA_IsTextPatternAvailablePropertyId,
                    UIA_IsTextEditPatternAvailablePropertyId,
                ] {
                    req.AddProperty(p).ok()?;
                }
                Some(Ui { auto, req })
            }
        }

        /// The properties of `el`, cached by one cross-process call; with its process id.
        fn read(&self, el: &IUIAutomationElement) -> (Props, u32) {
            let g = |id| unsafe { el.GetCachedPropertyValue(id) };
            let framework = g(UIA_FrameworkIdPropertyId)
                .ok()
                .and_then(|v| BSTR::try_from(&v).ok())
                .map(|b| b.to_string());
            let props = Props {
                control: g(UIA_ControlTypePropertyId)
                    .ok()
                    .and_then(|v| i32::try_from(&v).ok())
                    .unwrap_or(0),
                framework: framework.unwrap_or_default(),
                password: flag(g(UIA_IsPasswordPropertyId)) == Some(true),
                read_only: flag(g(UIA_ValueIsReadOnlyPropertyId)),
                text: flag(g(UIA_IsTextPatternAvailablePropertyId)) == Some(true),
                text_edit: flag(g(UIA_IsTextEditPatternAvailablePropertyId)) == Some(true),
            };
            let pid = g(UIA_ProcessIdPropertyId)
                .ok()
                .and_then(|v| i32::try_from(&v).ok())
                .unwrap_or(0);
            (props, pid as u32)
        }

        /// The system focus, classified; and whether it is a Chromium tree.
        fn focus(&self) -> (Field, bool) {
            let class = class_of(unsafe { GetForegroundWindow() });
            let el = unsafe { self.auto.GetFocusedElementBuildCache(&self.req) }.ok();
            let got = el.map(|e| self.read(&e));
            let own = got
                .as_ref()
                .is_some_and(|(_, pid)| *pid == std::process::id());
            let props = got.map(|(p, _)| p);
            let chromium = props.as_ref().is_some_and(Props::chromium);
            (classify(props.as_ref(), &class, own), chromium)
        }

        /// Test: the element of a window handle, as the same reading.
        #[cfg(test)]
        pub fn of_window(&self, hwnd: isize) -> Field {
            let el = unsafe { self.auto.ElementFromHandle(HWND(hwnd as *mut _)) }.unwrap();
            let el = unsafe { el.BuildUpdatedCache(&self.req) }.unwrap();
            classify(Some(&self.read(&el).0), "", false)
        }
    }

    fn class_of(h: HWND) -> String {
        let mut b = [0u16; 128];
        let n = unsafe { GetClassNameW(h, &mut b) };
        String::from_utf16_lossy(&b[..n.max(0) as usize])
    }

    /// Title of the foreground window, for "Pasted into ...".
    pub fn foreground_title() -> Option<String> {
        let mut b = [0u16; 256];
        let n = unsafe { GetWindowTextW(GetForegroundWindow(), &mut b) };
        let t = String::from_utf16_lossy(&b[..n.max(0) as usize]);
        (!t.trim().is_empty()).then_some(t)
    }

    /// The field with the focus now: one question to a thread of its own, started by the first one (COM and UI
    /// Automation are set up once and kept), answered within 150 ms or `Unknown`.
    pub fn field_now() -> Field {
        static ASKER: OnceLock<Option<Asker>> = OnceLock::new();
        let asker = ASKER.get_or_init(|| {
            Asker::start(ASK_TIMEOUT, || {
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let ui = Ui::new();
                move || ui.as_ref().map_or(Field::Unknown, |u| u.focus().0)
            })
        });
        asker.as_ref().map_or(Field::Unknown, Asker::ask)
    }

    type OnField = Box<dyn Fn(Field) -> bool>;

    thread_local! {
        static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
        static ON_FIELD: RefCell<Option<OnField>> = const { RefCell::new(None) };
    }

    /// A focus change anywhere: only one inside the foreground window of another program is read.
    unsafe extern "system" fn on_event(
        _hook: HWINEVENTHOOK,
        _event: u32,
        hwnd: HWND,
        _object: i32,
        _child: i32,
        _thread: u32,
        _time: u32,
    ) {
        if hwnd.is_invalid() || GetAncestor(hwnd, GA_ROOT) != GetForegroundWindow() {
            return;
        }
        let field = UI.with_borrow(|ui| {
            let ui = ui.as_ref()?;
            let (field, chromium) = ui.focus();
            if field != Field::Unknown || !chromium {
                return Some(field);
            }
            std::thread::sleep(CHROMIUM_RETRY);
            Some(ui.focus().0)
        });
        let done = ON_FIELD.with_borrow(|f| {
            f.as_ref()
                .is_some_and(|f| f(field.unwrap_or(Field::Unknown)))
        });
        if done {
            PostQuitMessage(0);
        }
    }

    /// While it lives, `on_field` hears every focus change inside the foreground window of another program and
    /// answers `true` once it is done (the watcher then ends); `on_timeout` runs once after `wait`. The thread,
    /// the hook and the timer exist only for that time. `None` when the thread could not be started.
    pub fn watch(
        wait: Duration,
        on_field: impl Fn(Field) -> bool + Send + 'static,
        on_timeout: impl FnOnce() + Send + 'static,
    ) -> Option<Watch> {
        let (ready, thread_id) = channel();
        let alive = Arc::new(AtomicBool::new(true));
        let flag = alive.clone();
        let ms = wait.as_millis().min(u128::from(u32::MAX)) as u32;
        spawn("focus-watch", move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            UI.set(Ui::new());
            ON_FIELD.set(Some(Box::new(on_field)));
            // The thread's message queue must exist before anyone posts to it.
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
            let _ = ready.send(GetCurrentThreadId());
            let hook = SetWinEventHook(
                EVENT_OBJECT_FOCUS,
                EVENT_OBJECT_FOCUS,
                None,
                Some(on_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            let timer = SetTimer(None, 0, ms, None);
            let mut timed_out = false;
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_TIMER {
                    timed_out = true;
                    break;
                }
                DispatchMessageW(&msg);
            }
            flag.store(false, Ordering::SeqCst);
            let _ = KillTimer(None, timer);
            let _ = UnhookWinEvent(hook);
            UI.set(None);
            ON_FIELD.set(None);
            CoUninitialize();
            if timed_out {
                on_timeout();
            }
        })
        .ok()?;
        thread_id.recv().ok().map(|id| Watch(id, alive))
    }

    /// Ends the watcher thread, unless it ended by itself (its id may belong to another thread by now).
    pub fn stop(thread_id: u32, alive: &AtomicBool) {
        if !alive.load(Ordering::SeqCst) {
            return;
        }
        unsafe {
            let _ = PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUTTON: i32 = 50000;
    const GROUP: i32 = 50026;
    const PANE: i32 = 50033;
    const WINDOW: i32 = 50032;
    const TEXT: i32 = 50020;
    const CUSTOM: i32 = 50025;

    fn p(control: i32) -> Props {
        Props {
            control,
            ..Props::default()
        }
    }

    /// The rows of the 2026-11-28 measurement on the owner's PC, and the rules around them.
    #[test]
    fn what_the_probe_saw_is_classified_the_way_it_was_decided() {
        let value = |control, read_only| Props {
            read_only: Some(read_only),
            ..p(control)
        };
        let table: Vec<(&str, Props, &str, Field)> = vec![
            // Windows' own controls
            ("win32 EDIT", value(EDIT, false), "", Field::Text),
            (
                "win32 EDIT read-only",
                value(EDIT, true),
                "",
                Field::NotText,
            ),
            (
                "win32 EDIT ES_PASSWORD",
                Props {
                    password: true,
                    ..value(EDIT, false)
                },
                "",
                Field::Password,
            ),
            ("win32 BUTTON", p(BUTTON), "", Field::NotText),
            // Qt: ValuePattern on groups of everything, so a Group with a value says nothing
            (
                "Qt Group with Value",
                value(GROUP, false),
                "",
                Field::Unknown,
            ),
            // A game window: the element is the window itself
            ("WoW Window", p(WINDOW), "", Field::Unknown),
            // The taskbar
            ("taskbar Pane", p(PANE), "Shell_TrayWnd", Field::NotText),
            ("desktop List", p(50008), "Progman", Field::NotText),
            // Edge: a read-only page, a select, a text input
            ("Edge document", value(DOCUMENT, true), "", Field::NotText),
            ("Edge select", p(COMBO), "", Field::Unknown),
            (
                "Edge input",
                Props {
                    text: true,
                    text_edit: true,
                    ..value(EDIT, false)
                },
                "",
                Field::Text,
            ),
            // Electron: a contenteditable is a document with the text patterns
            (
                "Electron contenteditable",
                Props {
                    text: true,
                    ..value(DOCUMENT, false)
                },
                "",
                Field::Text,
            ),
            ("Electron custom div", p(CUSTOM), "", Field::Unknown),
            (
                "Electron group with TextEdit",
                Props {
                    text_edit: true,
                    ..p(GROUP)
                },
                "",
                Field::Text,
            ),
            ("Text label without patterns", p(TEXT), "", Field::Unknown),
            (
                "combo box with text",
                Props {
                    text: true,
                    ..p(COMBO)
                },
                "",
                Field::Text,
            ),
            ("document without patterns", p(DOCUMENT), "", Field::Unknown),
        ];
        for (name, props, class, want) in table {
            assert_eq!(classify(Some(&props), class, false), want, "{name}");
        }
    }

    #[test]
    fn our_own_windows_and_no_element_are_unknown() {
        let edit = Props {
            read_only: Some(false),
            ..p(EDIT)
        };
        assert_eq!(classify(Some(&edit), "", true), Field::Unknown);
        assert_eq!(classify(None, "Notepad", false), Field::Unknown);
    }

    /// No element on the desktop or taskbar (explorer busy, wallpaper tools): still no text field.
    #[test]
    fn the_desktop_without_an_element_is_not_text() {
        for class in [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
        ] {
            assert_eq!(classify(None, class, false), Field::NotText, "{class}");
        }
    }

    #[test]
    fn a_read_only_text_edit_is_not_a_field() {
        let ro = Props {
            text_edit: true,
            read_only: Some(true),
            ..p(GROUP)
        };
        assert_eq!(classify(Some(&ro), "", false), Field::Unknown);
    }

    /// A detector that hangs costs one short wait, never the paste; the answer is "unknown".
    #[test]
    fn a_slow_detector_is_unknown_and_a_fast_one_answers() {
        let n = std::sync::atomic::AtomicU32::new(0);
        let asker = Asker::start(Duration::from_millis(60), move || {
            move || {
                if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    std::thread::sleep(Duration::from_millis(200));
                }
                Field::NotText
            }
        })
        .unwrap();
        assert_eq!(
            asker.ask(),
            Field::Unknown,
            "the first answer comes after the limit"
        );
        // The thread is still busy with the first question: the second waits behind it and gives up too.
        assert_eq!(asker.ask(), Field::Unknown);
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(asker.ask(), Field::NotText);
    }

    /// Real Win32 controls, read through UI Automation. The windows are never shown or activated: the
    /// element comes from the window handle, not from the system focus (which would need the foreground).
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_edit_password_and_button_controls() {
        use windows::core::w;
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let inst = GetModuleHandleW(None).unwrap();
            let top = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("focus test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                300,
                200,
                None,
                None,
                Some(inst.into()),
                None,
            )
            .unwrap();
            let child = |class: windows::core::PCWSTR, style: u32| {
                let style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style);
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    w!(""),
                    style,
                    5,
                    5,
                    200,
                    24,
                    Some(top),
                    None,
                    Some(inst.into()),
                    None,
                )
                .unwrap()
            };
            let (edit, password, button) = (
                child(w!("EDIT"), 0),
                child(w!("EDIT"), 0x20),
                child(w!("BUTTON"), 0),
            );
            let ui = Ui::new().expect("UI Automation");
            let got = [
                ui.of_window(edit.0 as isize),
                ui.of_window(password.0 as isize),
                ui.of_window(button.0 as isize),
            ];
            let _ = DestroyWindow(top);
            assert_eq!(got, [Field::Text, Field::Password, Field::NotText]);
        }
    }

    /// The thread answers within its limit whatever the foreground is (the owner's desktop here: nothing is typed).
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn the_focus_thread_answers_fast() {
        field_now(); // starts the thread
        let t = std::time::Instant::now();
        let f = field_now();
        println!("{f:?} in {:?}", t.elapsed());
        assert!(t.elapsed() < Duration::from_millis(160));
    }

    /// The watcher is a thread, a hook and one timer: the timer ends it once, and dropping it ends it at once
    /// without the timeout call.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn the_watcher_times_out_once_and_stops_when_dropped() {
        let (tx, rx) = std::sync::mpsc::channel();
        let t = tx.clone();
        let w = watch(
            Duration::from_millis(200),
            |_| false,
            move || t.send("timeout").unwrap(),
        );
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok("timeout"));
        drop(w);
        let w = watch(
            Duration::from_millis(300),
            |_| false,
            move || tx.send("late").unwrap(),
        );
        drop(w);
        assert!(
            rx.recv_timeout(Duration::from_millis(700)).is_err(),
            "no timeout call after a drop"
        );
    }
}
