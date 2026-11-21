//! Win32: Job Object for child processes, hidden consoles, clipboard
//! snapshot and restore, Ctrl+V through SendInput, console for the self-test.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn hide_console(cmd: &mut Command) {
    cmd.creation_flags(CREATE_NO_WINDOW);
}

// ------------------------------------------------------------------ job object

/// One job for the app's lifetime; children die with the app, even on a crash.
fn job() -> Option<usize> {
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    *JOB.get_or_init(|| unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            log::warn!("platform: CreateJobObjectW failed");
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            log::warn!("platform: SetInformationJobObject failed");
            return None;
        }
        // The handle is never closed: closing it is what kills the children.
        Some(handle as usize)
    })
}

pub fn assign_to_job(child: &Child) {
    let Some(job) = job() else { return };
    let ok = unsafe { AssignProcessToJobObject(job as HANDLE, child.as_raw_handle() as HANDLE) };
    if ok == 0 {
        log::warn!(
            "platform: AssignProcessToJobObject failed for pid {}",
            child.id()
        );
    }
}

// ------------------------------------------------------------------- clipboard

/// Formats backed by GDI handles, not HGLOBAL: cannot be copied as bytes.
const HANDLE_FORMATS: &[u32] = &[2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8E];
const SNAPSHOT_LIMIT: usize = 64 * 1024 * 1024;

/// Copy of every HGLOBAL clipboard format.
#[derive(Default)]
pub struct ClipboardSnapshot(Vec<(u32, Vec<u8>)>);

struct OpenGuard;

impl OpenGuard {
    /// Other apps hold the clipboard briefly; retry for up to one second.
    fn open() -> Result<Self, String> {
        let start = Instant::now();
        loop {
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Ok(Self);
            }
            if start.elapsed() > Duration::from_secs(1) {
                return Err("clipboard is busy".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

pub fn clipboard_snapshot() -> ClipboardSnapshot {
    let Ok(_guard) = OpenGuard::open() else {
        log::warn!("paste: clipboard busy, previous content will not be restored");
        return ClipboardSnapshot::default();
    };
    let mut out = Vec::new();
    let mut total = 0usize;
    let mut format = 0u32;
    loop {
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            break;
        }
        if HANDLE_FORMATS.contains(&format) {
            continue;
        }
        unsafe {
            let h = GetClipboardData(format) as HGLOBAL;
            if h.is_null() {
                continue;
            }
            let size = GlobalSize(h);
            if size == 0 || total + size > SNAPSHOT_LIMIT {
                continue;
            }
            let p = GlobalLock(h) as *const u8;
            if p.is_null() {
                continue;
            }
            out.push((format, std::slice::from_raw_parts(p, size).to_vec()));
            GlobalUnlock(h);
            total += size;
        }
    }
    ClipboardSnapshot(out)
}

fn put(format: u32, bytes: &[u8]) -> bool {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
        if h.is_null() {
            return false;
        }
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            GlobalFree(h);
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        GlobalUnlock(h);
        if SetClipboardData(format, h as HANDLE).is_null() {
            GlobalFree(h);
            return false;
        }
        true // the clipboard owns the memory now
    }
}

pub fn clipboard_restore(snapshot: ClipboardSnapshot) -> Result<(), String> {
    let _guard = OpenGuard::open()?;
    unsafe { EmptyClipboard() };
    for (format, bytes) in &snapshot.0 {
        put(*format, bytes);
    }
    Ok(())
}

pub fn clipboard_set_text(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes: Vec<u8> = wide.iter().flat_map(|w| w.to_le_bytes()).collect();
    let _guard = OpenGuard::open()?;
    unsafe { EmptyClipboard() };
    if put(CF_UNICODETEXT as u32, &bytes) {
        Ok(())
    } else {
        Err("could not write the clipboard".into())
    }
}

#[cfg(test)]
pub fn clipboard_get_text() -> Option<String> {
    let _guard = OpenGuard::open().ok()?;
    unsafe {
        let h = GetClipboardData(CF_UNICODETEXT as u32) as HGLOBAL;
        if h.is_null() {
            return None;
        }
        let p = GlobalLock(h) as *const u16;
        if p.is_null() {
            return None;
        }
        let len = GlobalSize(h) / 2;
        let slice = std::slice::from_raw_parts(p, len);
        let end = slice.iter().position(|&c| c == 0).unwrap_or(len);
        let s = String::from_utf16_lossy(&slice[..end]);
        GlobalUnlock(h);
        Some(s)
    }
}

// ---------------------------------------------------------------------- input

fn key_down(vk: u16) -> bool {
    (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
}

/// The hotkey's modifiers may still be held after release of the main key;
/// Ctrl+V would then become Ctrl+Alt+V. Wait until they are up.
pub fn wait_modifiers_released(timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        if ![VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .iter()
            .any(|&vk| key_down(vk))
        {
            return true;
        }
        if start.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn send_ctrl_v() -> Result<(), String> {
    let v = b'V' as u16;
    let inputs = [
        key(VK_CONTROL, false),
        key(v, false),
        key(v, true),
        key(VK_CONTROL, true),
    ];
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err("Windows blocked the paste keystroke (target may run as administrator)".into())
    }
}

// -------------------------------------------------------------------- console

/// Release builds have no console; the self-test attaches to the caller's.
pub fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}
