//! Win32: Job Object for child processes, hidden consoles, clipboard
//! snapshot and restore, Ctrl+V through SendInput, console for the self-test.

use super::{
    is_ole_plumbing, release_after_partial_paste, without_synthesized, ClipboardSnapshot, Key,
    HANDLE_FORMATS,
};
use crate::core::Lock;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, OpenClipboard, SetClipboardData,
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
    GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
    VK_SHIFT,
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
            CloseHandle(handle);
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

/// An own handle to a child process, to wait for its end on another thread
/// while the `Child` stays where it is (closing the original handle under a
/// waiting thread would be undefined).
pub struct ProcessExit(usize);

/// `None` when Windows refuses the duplicate.
pub fn process_exit(child: &Child) -> Option<ProcessExit> {
    use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut out: HANDLE = std::ptr::null_mut();
    // SAFETY: duplicates a live process handle into this process.
    let ok = unsafe {
        let me = GetCurrentProcess();
        DuplicateHandle(
            me,
            child.as_raw_handle() as HANDLE,
            me,
            &mut out,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    (ok != 0 && !out.is_null()).then_some(ProcessExit(out as usize))
}

impl ProcessExit {
    /// Blocks until the process has ended. No timeout, no polling.
    pub fn wait(&self) {
        use windows_sys::Win32::System::Threading::{WaitForSingleObject, INFINITE};
        unsafe { WaitForSingleObject(self.0 as HANDLE, INFINITE) };
    }
}

impl Drop for ProcessExit {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0 as HANDLE) };
    }
}

/// 128 random bits as 32 hex characters, from the system generator.
pub fn random_token() -> Result<String, String> {
    use windows_sys::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    let mut bytes = [0u8; 16];
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            16,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err("Windows gave no random numbers".into());
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Encrypt with the key of the signed-in Windows account (DPAPI, current user):
/// only this user on this PC reads it back. No prompt, no extra key to store.
pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    dpapi(data, true)
}

/// The reverse of `protect`; an error for data of another account or a damaged blob.
pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    dpapi(data, false)
}

fn dpapi(data: &[u8], seal: bool) -> Result<Vec<u8>, String> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    let ok = unsafe {
        if seal {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return Err("Windows could not ".to_string()
            + if seal { "protect" } else { "unprotect" }
            + " the data");
    }
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData.cast()) };
    Ok(bytes)
}

/// Ids of the processes that listen on IPv4 `port`, on the loopback address
/// or on every address (what a connection to 127.0.0.1:`port` can reach).
pub fn tcp_listeners(port: u16) -> Vec<u32> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, TCP_TABLE_OWNER_PID_LISTENER,
    };
    const AF_INET: u32 = 2;
    const INSUFFICIENT_BUFFER: u32 = 122;
    // A count, then rows of six DWORDs: state, local address, local port
    // (network order), remote address, remote port, owning pid.
    let mut table = vec![0u32; 1024];
    for _ in 0..3 {
        let mut bytes = (table.len() * 4) as u32;
        let rc = unsafe {
            GetExtendedTcpTable(
                table.as_mut_ptr().cast(),
                &mut bytes,
                0,
                AF_INET,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        match rc {
            0 => {
                let rows = table[0] as usize;
                return table[1..]
                    .as_chunks::<6>()
                    .0
                    .iter()
                    .take(rows)
                    .filter(|r| {
                        u16::from_be(r[2] as u16) == port && matches!(r[1], 0 | 0x0100_007F)
                    })
                    .map(|r| r[5])
                    .collect();
            }
            // The table grew between the two calls.
            INSUFFICIENT_BUFFER => table.resize((bytes as usize).div_ceil(4) + 64, 0),
            _ => break,
        }
    }
    Vec::new()
}

// ------------------------------------------------------------------- clipboard

const SNAPSHOT_LIMIT: usize = 64 * 1024 * 1024;
const BRIEF: Duration = Duration::from_secs(1);
/// A restore waits longer: the user's content is at stake.
const RESTORE_WAIT: Duration = Duration::from_secs(3);

struct OpenGuard;

impl OpenGuard {
    /// Other apps hold the clipboard briefly; retry for up to `wait`.
    fn open(wait: Duration) -> Result<Self, String> {
        Self::open_as(wait, std::ptr::null_mut())
    }

    /// Open it for `owner` (a window): what is put there on its behalf may be delay-rendered by it.
    fn open_as(wait: Duration, owner: HWND) -> Result<Self, String> {
        let start = Instant::now();
        loop {
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self);
            }
            if start.elapsed() > wait {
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

/// The registered name of a format; empty for the predefined ones.
fn format_name(format: u32) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClipboardFormatNameW(format, buf.as_mut_ptr(), 128) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// `15 "Name": why, ...` for the log: ids, names and reasons, never content.
pub fn describe_formats(formats: &[(u32, &str)]) -> String {
    let one = |(id, why): &(u32, &str)| match format_name(*id).as_str() {
        "" => format!("{id}: {why}"),
        name => format!("{id} \"{name}\": {why}"),
    };
    formats.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Copy every HGLOBAL format; `missing` says what could not be copied and why.
pub fn clipboard_snapshot() -> Result<ClipboardSnapshot, String> {
    let guard = OpenGuard::open(BRIEF)?;
    let mut listed = 0;
    let mut formats = Vec::new();
    let mut missing = Vec::new();
    let mut total = 0usize;
    let mut format = 0u32;
    loop {
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            break;
        }
        if format >= 0xC000 && is_ole_plumbing(&format_name(format)) {
            continue;
        }
        listed += 1;
        if HANDLE_FORMATS.contains(&format) {
            missing.push((format, "handle"));
            continue;
        }
        unsafe {
            let h = GetClipboardData(format) as HGLOBAL;
            if h.is_null() {
                missing.push((format, "null"));
                continue;
            }
            let size = GlobalSize(h);
            if size == 0 || total + size > SNAPSHOT_LIMIT {
                missing.push((format, "size"));
                continue;
            }
            let p = GlobalLock(h) as *const u8;
            if p.is_null() {
                missing.push((format, "lock"));
                continue;
            }
            formats.push((format, std::slice::from_raw_parts(p, size).to_vec()));
            GlobalUnlock(h);
            total += size;
        }
    }
    drop(guard);
    let copied: Vec<u32> = formats.iter().map(|(f, _)| *f).collect();
    let missing = without_synthesized(missing, &copied);
    log::debug!(
        "clipboard: snapshot: {listed} listed, {} copied, missing [{}]",
        formats.len(),
        describe_formats(&missing)
    );
    Ok(ClipboardSnapshot {
        formats,
        listed,
        missing,
    })
}

/// Moveable global memory holding a copy of `bytes`; freed on drop unless
/// the clipboard took it.
struct Global(HGLOBAL);

impl Global {
    fn new(bytes: &[u8]) -> Option<Self> {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
            if h.is_null() {
                return None;
            }
            let g = Self(h);
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            GlobalUnlock(h);
            Some(g)
        }
    }

    fn hand_to_clipboard(self, format: u32) -> bool {
        let ok = unsafe { !SetClipboardData(format, self.0 as HANDLE).is_null() };
        if ok {
            std::mem::forget(self); // the clipboard owns it now
        }
        ok
    }
}

impl Drop for Global {
    fn drop(&mut self) {
        unsafe { GlobalFree(self.0) };
    }
}

/// Memory for every format, before the clipboard is touched: an allocation failure leaves it as it was.
fn prepare(formats: &[(u32, Vec<u8>)]) -> Result<Vec<(u32, Global)>, String> {
    let mut prepared = Vec::with_capacity(formats.len());
    for (format, bytes) in formats {
        let g = Global::new(bytes).ok_or("out of memory for the clipboard")?;
        prepared.push((*format, g));
    }
    Ok(prepared)
}

/// Hand the prepared formats to the open clipboard.
fn hand_over(prepared: Vec<(u32, Global)>) -> Result<(), String> {
    let failed: Vec<u32> = prepared
        .into_iter()
        .filter_map(|(format, g)| (!g.hand_to_clipboard(format)).then_some(format))
        .collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("clipboard refused formats {failed:?}"))
    }
}

/// Replace the clipboard with `formats`. All memory is prepared before the
/// clipboard is emptied, so an allocation failure leaves it untouched.
fn write_formats(formats: &[(u32, Vec<u8>)], wait: Duration) -> Result<(), String> {
    let prepared = prepare(formats)?;
    let _guard = OpenGuard::open(wait)?;
    if unsafe { EmptyClipboard() } == 0 {
        return Err("could not empty the clipboard".into());
    }
    hand_over(prepared)
}

/// Puts back what the snapshot copied, also when it is incomplete.
pub fn clipboard_restore(snapshot: ClipboardSnapshot) -> Result<(), String> {
    write_formats(&snapshot.formats, RESTORE_WAIT)
}

// ----------------------------------------------------- delayed rendering (paste confirmation)

/// The dictated text while it waits on the clipboard unrendered (UTF-16, NUL ended), and when a program first
/// asked for it. Who asks for the text has pressed Ctrl+V (or is a clipboard manager that reads at once).
static RENDER_TEXT: Mutex<Option<Vec<u8>>> = Mutex::new(None);
static RENDER_ASKED: Mutex<Option<Instant>> = Mutex::new(None);

/// The window that owns the delayed text (a hidden message-only window on its own thread, the only one that
/// answers `WM_RENDERFORMAT`); `None` when it could not be made: the text is then set at once.
fn render_owner() -> Option<HWND> {
    static OWNER: OnceLock<Option<usize>> = OnceLock::new();
    let owner = OWNER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        crate::core::spawn("clipboard-owner", move || render_owner_thread(tx)).ok()?;
        rx.recv_timeout(Duration::from_secs(2))
            .ok()
            .filter(|&h| h != 0)
    });
    owner.map(|h| h as HWND)
}

/// Makes the window, reports it (0: failed), then pumps its messages for the life of the app.
fn render_owner_thread(ready: std::sync::mpsc::Sender<usize>) {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetMessageW, RegisterClassExW, HWND_MESSAGE, MSG,
        WNDCLASSEXW,
    };
    let class = wide("TrisprFlowLiteClipboardOwner");
    // SAFETY: a window class and window of this thread, which pumps its messages below.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let mut c: WNDCLASSEXW = std::mem::zeroed();
        c.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        c.lpfnWndProc = Some(render_proc);
        c.hInstance = instance;
        c.lpszClassName = class.as_ptr();
        RegisterClassExW(&c);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() || ready.send(hwnd as usize).is_err() {
            let _ = ready.send(0);
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}

/// `WM_RENDERFORMAT`: a program wants the text now; note it and hand it over (the requester holds the clipboard
/// open: no `OpenClipboard` here). `WM_DESTROYCLIPBOARD`: somebody else took the clipboard, the text is not needed.
unsafe extern "system" fn render_proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, WM_DESTROYCLIPBOARD, WM_RENDERFORMAT,
    };
    match msg {
        WM_RENDERFORMAT if w as u32 == CF_UNICODETEXT as u32 => {
            RENDER_ASKED.locked().get_or_insert_with(Instant::now);
            let text = RENDER_TEXT.locked().clone();
            if let Some(g) = text.and_then(|t| Global::new(&t)) {
                g.hand_to_clipboard(CF_UNICODETEXT as u32);
            }
            0
        }
        WM_DESTROYCLIPBOARD => {
            *RENDER_TEXT.locked() = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

/// Like `write_formats`, but the first format (the text) is only promised: `render_proc` provides it when a program
/// asks. The other formats are put at once.
fn write_delayed(formats: &[(u32, Vec<u8>)], wait: Duration) -> Result<(), String> {
    let ((text_format, text), rest) = formats.split_first().ok_or("nothing to put")?;
    let owner = render_owner().ok_or("no clipboard owner window")?;
    let prepared = prepare(rest)?;
    let _guard = OpenGuard::open_as(wait, owner)?;
    if unsafe { EmptyClipboard() } == 0 {
        return Err("could not empty the clipboard".into());
    }
    // After the empty: it tells the old owner, maybe this window, to drop its text.
    *RENDER_TEXT.locked() = Some(text.clone());
    *RENDER_ASKED.locked() = None;
    // A NULL handle promises the data later and returns NULL on success too: only the error code tells.
    let failed = unsafe {
        windows_sys::Win32::Foundation::SetLastError(0);
        SetClipboardData(*text_format, std::ptr::null_mut()).is_null()
            && windows_sys::Win32::Foundation::GetLastError() != 0
    };
    if failed {
        *RENDER_TEXT.locked() = None;
        return Err("clipboard refused the delayed text".into());
    }
    hand_over(prepared)
}

/// Did a program ask for the delayed text since it was put? Waits up to `within`, checking every 20 ms.
pub fn clipboard_text_requested(within: Duration) -> bool {
    let start = Instant::now();
    loop {
        if RENDER_ASKED.locked().is_some() {
            return true;
        }
        if start.elapsed() >= within {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The dictated text, marked "do not record": Win+V history, Cloud Clipboard
/// and clipboard managers skip content that carries these three formats.
/// Delay-rendered when possible (`Ok(true)`, see `clipboard_text_requested`); if that cannot be set up it is put at
/// once (`Ok(false)`), as before 0.7.24.
pub fn clipboard_set_text(text: &str) -> Result<bool, String> {
    use windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW;
    let bytes: Vec<u8> = (text.encode_utf16().chain(std::iter::once(0)))
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut formats = vec![(CF_UNICODETEXT as u32, bytes)];
    for name in [
        "ExcludeClipboardContentFromMonitorProcessing",
        "CanIncludeInClipboardHistory",
        "CanUploadToCloudClipboard",
    ] {
        match unsafe { RegisterClipboardFormatW(wide(name).as_ptr()) } {
            0 => log::warn!("platform: clipboard format {name} not registered"),
            id => formats.push((id, vec![0; 4])),
        }
    }
    match write_delayed(&formats, BRIEF) {
        Ok(()) => Ok(true),
        Err(e) => {
            log::warn!("paste: delayed rendering unavailable ({e}); the text is put at once");
            write_formats(&formats, BRIEF).map(|()| false)
        }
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
    keybd(vk, 0, if up { KEYEVENTF_KEYUP } else { 0 })
}

/// A key by scan code only (`wVk` 0): games read the scan code (raw input) and ignore virtual-key input.
fn scan_key(vk: u16, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    let up = if up { KEYEVENTF_KEYUP } else { 0 };
    keybd(0, scan, KEYEVENTF_SCANCODE | up)
}

fn keybd(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

const V: u16 = b'V' as u16;
/// Between V down and V up, as the old app's `enigo` 0.1.3 does (`key_click`): a game polls the key.
const V_HOLD: Duration = Duration::from_millis(20);

/// Ctrl down and V down, then (after `V_HOLD`) V up and Ctrl up. The recipe of the old Trispr Flow,
/// proven in WoW: Ctrl as virtual key, V by scan code only.
fn paste_inputs() -> ([INPUT; 2], [INPUT; 2]) {
    (
        [key(VK_CONTROL, false), scan_key(V, false)],
        [scan_key(V, true), key(VK_CONTROL, true)],
    )
}

pub fn send_ctrl_v() -> Result<(), String> {
    let (down, up) = paste_inputs();
    let mut sent = send(&down);
    if sent as usize == down.len() {
        std::thread::sleep(V_HOLD);
        sent += send(&up);
    }
    log::debug!(
        "paste: window class {}, SendInput {sent}/{}",
        foreground_class(),
        down.len() + up.len()
    );
    if sent as usize == down.len() + up.len() {
        return Ok(());
    }
    // Never leave Ctrl or V virtually held after a partial send.
    let ups: Vec<INPUT> = release_after_partial_paste(sent)
        .iter()
        .map(|k| match k {
            Key::VUp => scan_key(V, true),
            Key::CtrlUp => key(VK_CONTROL, true),
        })
        .collect();
    if !ups.is_empty() {
        send(&ups);
    }
    Err("Windows blocked the paste keystroke (target may run as administrator)".into())
}

fn send(inputs: &[INPUT]) -> u32 {
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    }
}

// ------------------------------------------------------------ windows, folders

/// The foreground window, unless it belongs to this app or there is none.
/// Read just before the paste: it is the window the text goes to.
pub fn foreground_window() -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (pid != 0 && pid != std::process::id()).then_some(hwnd as isize)
}

/// Class name of the foreground window, for the log.
fn foreground_class() -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(GetForegroundWindow(), buf.as_mut_ptr(), 128) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The system "exclamation" sound, once (time limit ended a take; the overlay's attention cue). Returns at once.
pub fn limit_cue() {
    // windows-sys has it only behind the Diagnostics_Debug feature: declared here instead.
    #[link(name = "user32")]
    extern "system" {
        fn MessageBeep(kind: u32) -> i32;
    }
    unsafe { MessageBeep(0x30) };
}

/// One recording tone as a 16-bit mono WAV in memory: a linear sweep 600 to 800 Hz (reversed when falling),
/// 100 ms, 10 ms fades so it does not click.
fn tone_wav(rising: bool) -> Vec<u8> {
    const RATE: u32 = 22_050;
    const N: usize = (RATE / 10) as usize;
    const FADE: usize = (RATE / 100) as usize;
    let (from, to) = if rising {
        (600.0, 800.0)
    } else {
        (800.0, 600.0)
    };
    let secs = N as f64 / RATE as f64;
    let mut out = Vec::with_capacity(44 + N * 2);
    let len = (N * 2) as u32;
    for part in [
        &b"RIFF"[..],
        &(36 + len).to_le_bytes(),
        b"WAVEfmt ",
        &16u32.to_le_bytes(),
        &1u16.to_le_bytes(),
        &1u16.to_le_bytes(),
        &RATE.to_le_bytes(),
        &(RATE * 2).to_le_bytes(),
        &2u16.to_le_bytes(),
        &16u16.to_le_bytes(),
        b"data",
        &len.to_le_bytes(),
    ] {
        out.extend_from_slice(part);
    }
    for i in 0..N {
        let t = i as f64 / RATE as f64;
        // Phase of a linear sweep: 2 pi (f0 t + (f1 - f0) t^2 / 2T).
        let phase = std::f64::consts::TAU * (from * t + (to - from) * t * t / (2.0 * secs));
        let fade = (i.min(N - 1 - i) as f64 / FADE as f64).min(1.0);
        let v = (phase.sin() * fade * 0.3 * f64::from(i16::MAX)) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// The tone a take's start (rising) or end (falling) makes. Returns at once: the system plays the
/// in-memory sound on its own thread. A newer sound replaces one still playing.
pub fn tone(rising: bool) {
    // windows-sys has PlaySoundW only behind a media feature: declared here instead.
    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(sound: *const u8, module: *mut core::ffi::c_void, flags: u32) -> i32;
    }
    const SND_ASYNC: u32 = 0x1;
    const SND_NODEFAULT: u32 = 0x2;
    const SND_MEMORY: u32 = 0x4;
    static UP: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    static DOWN: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let wav = if rising { &UP } else { &DOWN }.get_or_init(|| tone_wav(rising));
    // SND_ASYNC with SND_MEMORY: the buffer must stay valid while it plays; the statics never drop.
    unsafe {
        PlaySoundW(
            wav.as_ptr(),
            std::ptr::null_mut(),
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        )
    };
}

/// Mouse cursor position in physical pixels (virtual screen). One Win32
/// call on the calling thread; Tauri's `cursor_position` goes through the
/// main thread and cost 13 times the CPU cycles (overlay measurement).
pub fn cursor_position() -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

/// The user's Documents folder (Known Folder, follows OneDrive redirection).
pub fn documents_dir() -> Option<std::path::PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
    };
    let mut raw: windows_sys::core::PWSTR = std::ptr::null_mut();
    let hr = unsafe {
        SHGetKnownFolderPath(
            &FOLDERID_Documents,
            KF_FLAG_DEFAULT as u32,
            std::ptr::null_mut(),
            &mut raw,
        )
    };
    let path = (hr >= 0 && !raw.is_null()).then(|| {
        let len = (0..).take_while(|&i| unsafe { *raw.add(i) } != 0).count();
        let wide = unsafe { std::slice::from_raw_parts(raw, len) };
        std::path::PathBuf::from(String::from_utf16_lossy(wide))
    });
    unsafe { CoTaskMemFree(raw as *const _) };
    path
}

/// Show an existing folder in Explorer. Only folders: nothing is executed.
pub fn open_folder(path: &std::path::Path) -> Result<(), String> {
    // `is_dir` on a UNC path already opens a connection to that machine.
    if crate::core::paths::is_network(&path.to_string_lossy()) {
        return Err(crate::core::paths::NETWORK_REFUSED.into());
    }
    if !path.is_absolute() || !path.is_dir() {
        return Err(format!("Folder not found: {}", path.display()));
    }
    shell_open(&path.display().to_string())
        .then_some(())
        .ok_or_else(|| format!("Explorer could not open {}", path.display()))
}

/// Is the drive letter of `p` a network drive? (UNC paths are `paths::is_network`.)
pub fn remote_drive(p: &std::path::Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOTE: u32 = 4;
    let s = p.to_string_lossy();
    let letter = s
        .as_bytes()
        .first()
        .filter(|_| s.as_bytes().get(1) == Some(&b':'));
    let Some(l) = letter else { return false };
    let root: Vec<u16> = format!("{}:\\", *l as char)
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: a NUL-terminated root path that lives through the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

/// Bytes free for this user on the drive of `p` (its nearest folder that exists); `None` when Windows cannot say.
pub fn free_space(p: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let dir = p.ancestors().find(|a| a.is_dir())?;
    let w: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: a NUL-terminated folder path that lives through the call; the two totals are not wanted (null).
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            w.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

/// The local fixed drives (`C:\`, `D:\`...), never network, removable or optical ones.
pub fn fixed_drives() -> Vec<std::path::PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: plain queries; the root is NUL-terminated and lives through the call.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask >> i & 1 == 1)
        .map(|i| format!("{}:\\", (b'A' + i) as char))
        .filter(|r| {
            let w: Vec<u16> = r.encode_utf16().chain([0]).collect();
            unsafe { GetDriveTypeW(w.as_ptr()) == DRIVE_FIXED }
        })
        .map(Into::into)
        .collect()
}

/// Open an `https://` page in the default browser. Anything else is refused.
pub fn open_url(url: &str) -> Result<(), String> {
    if !super::is_web_page(url) {
        return Err("Only https links are opened.".into());
    }
    shell_open(url)
        .then_some(())
        .ok_or_else(|| "The browser could not be started.".into())
}

fn shell_open(target: &str) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let (verb, file) = (wide("open"), wide(target));
    // SW_SHOWNORMAL; a result above 32 means success.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    r as usize > 32
}

// ------------------------------------------------------------------- autostart

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// The product name: the uninstaller Tauri generates deletes exactly this value.
const RUN_VALUE: &str = "Trispr Flow Lite";

pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The command in `HKCU\...\Run\Trispr Flow Lite`, if the value exists.
pub fn autostart_get() -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut _,
            &mut bytes,
        )
    };
    if r != 0 {
        return None;
    }
    let len = (bytes as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..len.min(buf.len())]))
}

/// Write (`Some(command)`) or delete (`None`) the Run value. Per user, no
/// administrator rights.
pub fn autostart_set(command: Option<&str>) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
    };
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    let r = match command {
        Some(c) => {
            let data = wide(c);
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    value.as_ptr(),
                    REG_SZ,
                    data.as_ptr() as *const _,
                    (data.len() * 2) as u32,
                )
            }
        }
        None => {
            match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) } {
                2 => 0, // ERROR_FILE_NOT_FOUND: already gone
                e => e,
            }
        }
    };
    if r == 0 {
        Ok(())
    } else {
        Err(format!("autostart: registry error {r}"))
    }
}

// -------------------------------------------------------------------- console

/// Release builds have no console; the self-test attaches to the caller's.
pub fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

// ----------------------------------------------------------------- popup menu

/// Shows a native popup menu (`show` blocks until it closes) owned by window `own`. Windows closes a
/// popup menu on a click elsewhere only for the foreground window, and may refuse us the foreground.
/// Two low-level hooks, only while the menu is open, close it on a click outside it and on Esc (which
/// then does not reach the app you type in); `on_main` must set them on the main thread, whose menu
/// loop pumps their messages. Should `own` have become the foreground window, the window that had it
/// gets it back. Returns the foreground window before and after, and whether it was given back.
pub fn popup_menu(own: isize, on_main: impl Fn(fn()), show: impl FnOnce()) -> (isize, isize, bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};
    // SAFETY: reads the foreground window; gives it back only to the window that had it.
    let before = unsafe { GetForegroundWindow() } as isize;
    on_main(|| menu_hooks(true));
    show();
    on_main(|| menu_hooks(false));
    let after = unsafe { GetForegroundWindow() } as isize;
    let back = after == own && before != own && before != 0;
    (
        before,
        after,
        back && unsafe { SetForegroundWindow(before as _) } != 0,
    )
}

static MENU_HOOKS: [std::sync::atomic::AtomicIsize; 2] =
    [const { std::sync::atomic::AtomicIsize::new(0) }; 2];

/// Sets (or removes) the mouse and keyboard hooks of an open menu. Main thread only.
fn menu_hooks(on: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowsHookExW, UnhookWindowsHookEx, HOOKPROC, WH_KEYBOARD_LL, WH_MOUSE_LL,
    };
    let procs: [(_, HOOKPROC); 2] = [
        (WH_MOUSE_LL, Some(on_mouse)),
        (WH_KEYBOARD_LL, Some(on_key)),
    ];
    // SAFETY: this process's own hook procedures; each is removed by the thread that set it.
    unsafe {
        for (slot, (kind, f)) in MENU_HOOKS.iter().zip(procs) {
            let old = slot.swap(0, Relaxed);
            if old != 0 {
                UnhookWindowsHookEx(old as _);
            }
            if on {
                slot.store(
                    SetWindowsHookExW(kind, f, GetModuleHandleW(std::ptr::null()), 0) as isize,
                    Relaxed,
                );
            }
        }
    }
}

/// A button pressed anywhere but on a menu (window class #32768) closes the menu; the click goes on.
unsafe extern "system" fn on_mouse(code: i32, w: usize, l: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if code >= 0 && matches!(w as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
        let hit = WindowFromPoint((*(l as *const MSLLHOOKSTRUCT)).pt);
        if GetClassLongPtrW(hit, GCW_ATOM) != 32768 {
            EndMenu();
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

/// Esc closes the menu and goes nowhere else.
unsafe extern "system" fn on_key(code: i32, w: usize, l: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if code >= 0 && w as u32 == WM_KEYDOWN && (*(l as *const KBDLLHOOKSTRUCT)).vkCode == 0x1B {
        EndMenu();
        return 1;
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

// ------------------------------------------------------- push-to-talk release

/// Which key-up ends a push-to-talk take, and once only. Pure.
pub struct PttKey {
    vk: u32,
    fired: bool,
}

impl PttKey {
    pub fn new(vk: u32) -> Self {
        Self { vk, fired: false }
    }

    /// True once: the first key-up of the watched key. Injected ones count: the Stream Dock, Sunshine,
    /// G Hub or PowerToys send the owner's key that way, and ignoring them left takes recording
    /// (2026-12-04: three takes merged into one).
    pub fn takes(&mut self, vk: u32, up: bool) -> bool {
        let hit = up && vk == self.vk && !self.fired;
        self.fired |= hit;
        hit
    }
}

/// The watched key and what to do on its release; set while the hook runs.
static PTT: Mutex<Option<Watch>> = Mutex::new(None);
type Watch = (PttKey, Box<dyn Fn() + Send>);
/// Thread id of the hook thread (its message loop), 0 when none runs.
static PTT_THREAD: Mutex<u32> = Mutex::new(0);

/// Is the release of the PTT key watched by the hook right now?
pub fn ptt_hook_active() -> bool {
    PTT.locked().is_some()
}

/// The library reports a release by polling `GetAsyncKeyState`, which stays 0 while a game reads raw
/// input (owner test in WoW, 2026-11-29). A low-level keyboard hook sees the key go up. Runs on its own
/// thread with a message loop; `on_up` is called once, on that thread, and must return quickly. Only
/// while a PTT take records: `ptt_hook_stop` removes it. False when Windows refused the hook.
pub fn ptt_hook_start(vk: u32, on_up: impl Fn() + Send + 'static) -> bool {
    ptt_hook_stop();
    *PTT.locked() = Some((PttKey::new(vk), Box::new(on_up)));
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = crate::core::spawn("ptt-hook", move || ptt_hook_thread(tx));
    let tid = spawned
        .ok()
        .and_then(|()| rx.recv_timeout(Duration::from_secs(2)).ok())
        .filter(|&t| t != 0);
    match tid {
        Some(t) => *PTT_THREAD.locked() = t,
        None => *PTT.locked() = None,
    }
    tid.is_some()
}

/// Removes the hook (no-op when none runs). Does not wait for the thread.
pub fn ptt_hook_stop() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
    *PTT.locked() = None;
    let tid = std::mem::take(&mut *PTT_THREAD.locked());
    if tid != 0 {
        // SAFETY: asks the hook thread to leave its message loop.
        unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
    }
}

/// Sets the hook, tells `ready` the thread id (0: failed), pumps messages until WM_QUIT, removes it.
fn ptt_hook_thread(ready: std::sync::mpsc::Sender<u32>) {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMessageW, PeekMessageW, SetWindowsHookExW, UnhookWindowsHookEx, MSG, PM_NOREMOVE,
        WH_KEYBOARD_LL, WM_USER,
    };
    // SAFETY: this process's own hook procedure, set and removed on this thread, which pumps its messages.
    unsafe {
        let hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(on_ptt_key),
            GetModuleHandleW(std::ptr::null()),
            0,
        );
        if hook.is_null() {
            log::warn!("hotkeys: push-to-talk release hook refused by Windows");
            let _ = ready.send(0);
            return;
        }
        // Creates the thread's message queue before anyone posts WM_QUIT to it.
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(
            &mut msg,
            std::ptr::null_mut(),
            WM_USER,
            WM_USER,
            PM_NOREMOVE,
        );
        // Nobody waits any more: do not leave a hook behind.
        if ready.send(GetCurrentThreadId()).is_ok() {
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
        }
        UnhookWindowsHookEx(hook);
    }
}

/// The key-up of the PTT key ends the take; every key goes on to the program in front.
unsafe extern "system" fn on_ptt_key(code: i32, w: usize, l: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if code >= 0 {
        let k = &*(l as *const KBDLLHOOKSTRUCT);
        let up = matches!(w as u32, WM_KEYUP | WM_SYSKEYUP);
        if let Some((key, on_up)) = PTT.locked().as_mut() {
            if up && k.vkCode == key.vk {
                log::debug!(
                    "hotkeys: hook saw the key up (injected: {}, in front: {})",
                    k.flags & LLKHF_INJECTED != 0,
                    foreground_class()
                );
            }
            if key.takes(k.vkCode, up) {
                on_up();
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

/// Test helper: the clipboard text.
#[cfg(test)]
pub mod test_clipboard {
    use super::*;

    pub fn get_text() -> Option<String> {
        let _guard = OpenGuard::open(BRIEF).ok()?;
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

    /// The bytes of a registered format (`None`: not on the clipboard).
    pub fn get_named(name: &str) -> Option<Vec<u8>> {
        use windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW;
        let _guard = OpenGuard::open(BRIEF).ok()?;
        unsafe {
            let h = GetClipboardData(RegisterClipboardFormatW(wide(name).as_ptr())) as HGLOBAL;
            if h.is_null() {
                return None;
            }
            let p = GlobalLock(h) as *const u8;
            let bytes =
                (!p.is_null()).then(|| std::slice::from_raw_parts(p, GlobalSize(h)).to_vec());
            GlobalUnlock(h);
            bytes
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_wav_is_a_valid_bounded_sweep() {
        for rising in [true, false] {
            let w = tone_wav(rising);
            let n = 2205; // 100 ms at 22.05 kHz
            assert_eq!(w.len(), 44 + n * 2);
            assert_eq!(&w[..4], b"RIFF");
            assert_eq!(&w[8..16], b"WAVEfmt ");
            assert_eq!(
                u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize,
                w.len() - 8
            );
            assert_eq!(
                u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize,
                n * 2
            );
            let s: Vec<i16> = w[44..]
                .chunks(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect();
            let peak = s.iter().map(|v| i32::from(*v).abs()).max().unwrap();
            assert!(
                peak > 5000 && peak <= (0.31 * 32767.0) as i32,
                "peak {peak}"
            );
            assert!(s[0].abs() < 300 && s[n - 1].abs() < 300, "faded ends");
        }
        assert_ne!(tone_wav(true), tone_wav(false));
    }

    /// Plays the real sound: run by hand only (`cargo test -- --ignored tone_plays`).
    #[test]
    #[ignore]
    fn tone_plays() {
        tone(true);
        std::thread::sleep(std::time::Duration::from_millis(300));
        tone(false);
        std::thread::sleep(std::time::Duration::from_millis(300));
    }

    /// The old app's recipe, proven in WoW: Ctrl as virtual key, V by scan code only (wVk 0).
    #[test]
    fn paste_is_ctrl_by_vk_and_v_by_scan_code() {
        let (down, up) = paste_inputs();
        let ki = |i: &INPUT| unsafe {
            (
                i.Anonymous.ki.wVk,
                i.Anonymous.ki.wScan,
                i.Anonymous.ki.dwFlags,
            )
        };
        let (ctrl_d, v_d, v_u, ctrl_u) = (ki(&down[0]), ki(&down[1]), ki(&up[0]), ki(&up[1]));
        assert_eq!(ctrl_d, (VK_CONTROL, 0, 0));
        assert_eq!(ctrl_u, (VK_CONTROL, 0, KEYEVENTF_KEYUP));
        // US and German layout: the scan code of V is 0x2F.
        assert_eq!(v_d, (0, 0x2F, KEYEVENTF_SCANCODE));
        assert_eq!(v_u, (0, 0x2F, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP));
    }

    #[test]
    fn only_the_user_releasing_the_ptt_key_ends_the_take_and_only_once() {
        const Y: u32 = 0x59;
        const CTRL: u32 = 0x11;
        let mut k = PttKey::new(Y);
        assert!(!k.takes(Y, false), "key down");
        assert!(!k.takes(CTRL, true), "modifier up");
        assert!(!k.takes(0x58, true), "another key up");
        assert!(k.takes(Y, true), "the key up");
        assert!(!k.takes(Y, true), "a second key up of the same take");
    }
}
