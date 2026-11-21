//! M7: hooks active only after a paste (T8).
//!
//! Hook calls and callback logic mirror the old app (uiautomation_capture.rs):
//! SetWindowsHookExW WH_KEYBOARD_LL + WH_MOUSE_LL on a thread with a message loop,
//! callbacks keep modifier state in thread locals, store an atomic, and try_send Enter
//! over a sync_channel(1). Paste = clipboard + SendInput Ctrl+V (what enigo 0.1 does).
//!
//! Phases:
//!   A cycles   install + remove both hooks N times on a fresh thread each. No user input.
//!   B always   hooks permanent for S seconds while the user types (old app behaviour).
//!   C paste    hooks installed only right after a paste, removed after Enter or timeout.
//! Privacy: key codes are not logged, only class (enter / other / mouse).

use std::cell::RefCell;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

type Hook = isize;
type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}
#[repr(C)]
#[derive(Default)]
struct Msg {
    hwnd: isize,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
}
#[repr(C)]
struct KbdLl {
    vk: u32,
    scan: u32,
    flags: u32,
    time: u32,
    extra: usize,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct KeybdInput {
    vk: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}
#[repr(C)]
union InputU {
    ki: KeybdInput,
    _pad: [u8; 32],
}
#[repr(C)]
struct Input {
    typ: u32,
    u: InputU,
}

#[link(name = "user32")]
extern "system" {
    fn SetWindowsHookExW(id: i32, f: Option<HookProc>, hmod: isize, tid: u32) -> Hook;
    fn UnhookWindowsHookEx(h: Hook) -> i32;
    fn CallNextHookEx(h: Hook, code: i32, w: usize, l: isize) -> isize;
    fn GetMessageW(m: *mut Msg, hwnd: isize, lo: u32, hi: u32) -> i32;
    fn PeekMessageW(m: *mut Msg, hwnd: isize, lo: u32, hi: u32, remove: u32) -> i32;
    fn PostThreadMessageW(tid: u32, msg: u32, w: usize, l: isize) -> i32;
    fn SendInput(n: u32, inputs: *const Input, size: i32) -> u32;
    fn OpenClipboard(hwnd: isize) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(fmt: u32, h: isize) -> isize;
    fn CloseClipboard() -> i32;
    fn GetForegroundWindow() -> isize;
}
#[link(name = "kernel32")]
extern "system" {
    fn QueryPerformanceCounter(v: *mut i64) -> i32;
    fn QueryPerformanceFrequency(v: *mut i64) -> i32;
    fn GetCurrentThreadId() -> u32;
    fn GetTickCount() -> u32;
    fn GlobalAlloc(flags: u32, bytes: usize) -> isize;
    fn GlobalLock(h: isize) -> *mut u8;
    fn GlobalUnlock(h: isize) -> i32;
    fn GetLastError() -> u32;
}

const WH_KEYBOARD_LL: i32 = 13;
const WH_MOUSE_LL: i32 = 14;
const WM_QUIT: u32 = 0x0012;
const VK_RETURN: u32 = 0x0D;
const VK_SHIFT: [u32; 3] = [0x10, 0xA0, 0xA1];
const LLKHF_INJECTED: u32 = 0x10;

fn qpc() -> i64 {
    let mut v = 0;
    unsafe { QueryPerformanceCounter(&mut v) };
    v
}
fn qpf() -> f64 {
    let mut v = 0;
    unsafe { QueryPerformanceFrequency(&mut v) };
    v as f64
}
fn us(delta: i64) -> f64 {
    delta as f64 / qpf() * 1e6
}
fn ms_since(a: i64, b: i64) -> f64 {
    us(b - a) / 1000.0
}

#[derive(Clone)]
struct Ev {
    t: i64,      // qpc at callback entry
    dur: i64,    // qpc ticks spent in our callback logic
    class: &'static str, // enter | key | mouse_up | mouse_other
    injected: bool,
    lag_ms: i64, // GetTickCount at callback minus event time stamp
}

static KEY_ACTIVITY: AtomicU64 = AtomicU64::new(0);
thread_local! {
    static TX: RefCell<Option<mpsc::SyncSender<()>>> = const { RefCell::new(None) };
    static SHIFT: RefCell<bool> = const { RefCell::new(false) };
    static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn kb_proc(code: i32, w: usize, l: isize) -> isize {
    if code >= 0 {
        let t0 = qpc();
        let k = &*(l as *const KbdLl);
        let msg = w as u32;
        let down = msg == 0x0100 || msg == 0x0104;
        let up = msg == 0x0101 || msg == 0x0105;
        if (down || up) && VK_SHIFT.contains(&k.vk) {
            SHIFT.with(|s| *s.borrow_mut() = down);
        }
        let mut class = "key";
        if down && !matches!(k.vk, 0x0D | 0x10 | 0xA0 | 0xA1 | 0x11 | 0xA2 | 0xA3 | 0x12 | 0xA4 | 0xA5) {
            KEY_ACTIVITY.store(t0 as u64, Ordering::Relaxed);
        }
        if msg == 0x0100 && k.vk == VK_RETURN && !SHIFT.with(|s| *s.borrow()) {
            class = "enter";
            TX.with(|c| {
                if let Some(tx) = c.borrow().as_ref() {
                    let _ = tx.try_send(());
                }
            });
        }
        let t1 = qpc();
        if down {
            let lag = GetTickCount().wrapping_sub(k.time) as i32 as i64;
            EVENTS.with(|e| e.borrow_mut().push(Ev { t: t0, dur: t1 - t0, class, injected: k.flags & LLKHF_INJECTED != 0, lag_ms: lag }));
        }
    }
    CallNextHookEx(0, code, w, l)
}

unsafe extern "system" fn mouse_proc(code: i32, w: usize, l: isize) -> isize {
    if code >= 0 {
        let t0 = qpc();
        let msg = w as u32;
        let class = if matches!(msg, 0x0202 | 0x0205) {
            KEY_ACTIVITY.store(t0 as u64, Ordering::Relaxed);
            "mouse_up"
        } else {
            "mouse_other" // includes every WM_MOUSEMOVE: this is the hot path
        };
        let t1 = qpc();
        // moves are counted but only clicks are stored, to keep the log small
        EVENTS.with(|e| {
            let mut e = e.borrow_mut();
            if class == "mouse_up" {
                e.push(Ev { t: t0, dur: t1 - t0, class, injected: false, lag_ms: 0 });
            } else {
                MOVE_N.with(|n| *n.borrow_mut() += 1);
                MOVE_DUR.with(|n| n.borrow_mut().push(t1 - t0));
            }
        });
    }
    CallNextHookEx(0, code, w, l)
}
thread_local! {
    static MOVE_N: RefCell<u64> = const { RefCell::new(0) };
    static MOVE_DUR: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
}

struct Ready {
    tid: u32,
    t_thread: i64,
    t_kb_done: i64,
    t_mouse_done: i64,
    kb_ok: bool,
    mouse_ok: bool,
}
struct Done {
    events: Vec<Ev>,
    move_n: u64,
    move_dur: Vec<i64>,
    t_unhooked: i64,
}
struct Session {
    tid: u32,
    t_start: i64,
    ready: Ready,
    enter_rx: mpsc::Receiver<()>,
    join: std::thread::JoinHandle<Done>,
}

/// Spawn the hook thread (as the old app: one thread, hooks + message loop).
fn start_hooks() -> Session {
    let (ready_tx, ready_rx) = mpsc::channel::<Ready>();
    let (etx, erx) = mpsc::sync_channel::<()>(1);
    let t_start = qpc();
    let join = std::thread::spawn(move || unsafe {
        let t_thread = qpc();
        let mut m = Msg::default();
        PeekMessageW(&mut m, 0, 0, 0, 0); // force a message queue before anyone posts to us
        TX.with(|c| *c.borrow_mut() = Some(etx));
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), 0, 0);
        let t_kb_done = qpc();
        let mo = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), 0, 0);
        let t_mouse_done = qpc();
        let _ = ready_tx.send(Ready { tid: GetCurrentThreadId(), t_thread, t_kb_done, t_mouse_done, kb_ok: kb != 0, mouse_ok: mo != 0 });
        while GetMessageW(&mut m, 0, 0, 0) > 0 {}
        if mo != 0 {
            UnhookWindowsHookEx(mo);
        }
        if kb != 0 {
            UnhookWindowsHookEx(kb);
        }
        let t_unhooked = qpc();
        Done {
            events: EVENTS.with(|e| e.borrow().clone()),
            move_n: MOVE_N.with(|n| *n.borrow()),
            move_dur: MOVE_DUR.with(|n| n.borrow().clone()),
            t_unhooked,
        }
    });
    let ready = ready_rx.recv_timeout(Duration::from_secs(5)).expect("hook thread did not report ready");
    Session { tid: ready.tid, t_start, ready, enter_rx: erx, join }
}

/// Stop: post WM_QUIT, join. Returns (t_post, t_joined, done).
fn stop_hooks(s: Session) -> (i64, i64, Done, Ready, i64) {
    let t_post = qpc();
    unsafe { PostThreadMessageW(s.tid, WM_QUIT, 0, 0) };
    let done = s.join.join().expect("hook thread panicked");
    let t_joined = qpc();
    (t_post, t_joined, done, s.ready, s.t_start)
}

fn set_clipboard(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(0) == 0 {
            return Err(format!("OpenClipboard failed {}", GetLastError()));
        }
        EmptyClipboard();
        let h = GlobalAlloc(0x0002, wide.len() * 2);
        let p = GlobalLock(h);
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, p, wide.len() * 2);
        GlobalUnlock(h);
        let r = SetClipboardData(13, h);
        CloseClipboard();
        if r == 0 {
            return Err(format!("SetClipboardData failed {}", GetLastError()));
        }
    }
    Ok(())
}

fn send_ctrl_v() -> u32 {
    let k = |vk: u16, flags: u32| Input { typ: 1, u: InputU { ki: KeybdInput { vk, scan: 0, flags, time: 0, extra: 0 } } };
    let v = [k(0x11, 0), k(0x56, 0), k(0x56, 2), k(0x11, 2)];
    unsafe { SendInput(4, v.as_ptr(), std::mem::size_of::<Input>() as i32) }
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[((s.len() - 1) as f64 * p).round() as usize]
}
fn summ(name: &str, v: &[f64], unit: &str) -> String {
    format!("{name}: n={} min={:.2} median={:.2} p95={:.2} max={:.2} ({unit})", v.len(), pct(v, 0.0), pct(v, 0.5), pct(v, 0.95), pct(v, 1.0))
}

struct Args {
    dry: bool,
    cycles: usize,
    always_s: u64,
    rounds: usize,
    window_s: u64,
    hook_first: bool,
    skip_user: bool,
    out_prefix: String,
    note: String,
}

fn main() {
    let mut a = Args { dry: false, cycles: 30, always_s: 15, rounds: 3, window_s: 30, hook_first: false, skip_user: false, out_prefix: String::new(), note: String::new() };
    let v: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < v.len() {
        let nx = |i: &mut usize| {
            *i += 1;
            v.get(*i).cloned().unwrap_or_default()
        };
        match v[i].as_str() {
            "--dry-run" => a.dry = true,
            "--hook-first" => a.hook_first = true,
            "--cycles-only" => a.skip_user = true,
            "--cycles" => a.cycles = nx(&mut i).parse().unwrap_or(30),
            "--always-s" => a.always_s = nx(&mut i).parse().unwrap_or(15),
            "--rounds" => a.rounds = nx(&mut i).parse().unwrap_or(3),
            "--window-s" => a.window_s = nx(&mut i).parse().unwrap_or(30),
            "--out-prefix" => a.out_prefix = nx(&mut i),
            "--note" => a.note = nx(&mut i),
            "-h" | "--help" => {
                println!("m7-hooks [--dry-run] [--cycles-only] [--cycles N] [--always-s S] [--rounds N] [--window-s S] [--hook-first] [--out-prefix PATH] [--note TEXT]");
                return;
            }
            o => {
                eprintln!("unknown argument {o}");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    if a.dry {
        println!("layout check: INPUT = {} bytes (must be 40), MSG = {} bytes (must be 48)", std::mem::size_of::<Input>(), std::mem::size_of::<Msg>());
        a.cycles = 3;
        a.skip_user = true; // dry run never types, pastes or touches the clipboard
    }
    if a.out_prefix.is_empty() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        a.out_prefix = format!("m7-{}{}", if a.dry { "dryrun-" } else { "" }, t);
    }
    if let Some(p) = std::path::Path::new(&a.out_prefix).parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let mut summary: Vec<String> = vec![format!("M7 hooks only after a paste{}", if a.dry { "  DRY RUN, NOT A RESULT" } else { "" }), format!("note: {}", a.note), format!("qpc frequency: {} Hz", qpf())];

    // ---------- A: install / remove cost ----------
    let mut cyc = vec!["cycle,thread_start_ms,kb_install_ms,mouse_install_ms,install_total_ms,uninstall_ms,kb_ok,mouse_ok".to_string()];
    let (mut tot, mut unin, mut kbi) = (vec![], vec![], vec![]);
    println!("A: {} install/remove cycles (no input needed) ...", a.cycles);
    for c in 0..a.cycles {
        let s = start_hooks();
        let (t_post, t_joined, done, r, t0) = stop_hooks(s);
        let _ = done.t_unhooked;
        let row = (ms_since(t0, r.t_thread), ms_since(r.t_thread, r.t_kb_done), ms_since(r.t_kb_done, r.t_mouse_done), ms_since(t0, r.t_mouse_done), ms_since(t_post, t_joined));
        println!("  cycle {c}: install {:.3} ms (kb {:.3}), remove {:.3} ms, kb_ok={} mouse_ok={}", row.3, row.1, row.4, r.kb_ok, r.mouse_ok);
        cyc.push(format!("{c},{:.4},{:.4},{:.4},{:.4},{:.4},{},{}", row.0, row.1, row.2, row.3, row.4, r.kb_ok, r.mouse_ok));
        tot.push(row.3);
        unin.push(row.4);
        kbi.push(row.1);
    }
    summary.push("A cycles (fresh thread each; install = thread spawn until both SetWindowsHookExW returned):".into());
    summary.push(format!("  {}", summ("install total", &tot, "ms")));
    summary.push(format!("  {}", summ("keyboard hook call", &kbi, "ms")));
    summary.push(format!("  {}", summ("remove (WM_QUIT until thread joined)", &unin, "ms")));
    std::fs::write(format!("{}-cycles.csv", a.out_prefix), cyc.join("\n") + "\n").unwrap();

    let mut events_csv = vec!["phase,round,t_ms,class,injected,callback_us,lag_ms".to_string()];

    if !a.skip_user {
        // ---------- B: hooks permanent ----------
        println!("\nB: hooks permanent for {} s. Click into any text field and TYPE normally (letters, a few clicks, mouse moves). Starting in 5 s ...", a.always_s);
        std::thread::sleep(Duration::from_secs(5));
        let s = start_hooks();
        let t0 = qpc();
        println!("   hooks ON. Type now.");
        std::thread::sleep(Duration::from_secs(a.always_s));
        let (_, _, done, _, _) = stop_hooks(s);
        println!("   hooks OFF.");
        let keys: Vec<f64> = done.events.iter().filter(|e| e.class == "key" || e.class == "enter").map(|e| us(e.dur)).collect();
        let clicks: Vec<f64> = done.events.iter().filter(|e| e.class == "mouse_up").map(|e| us(e.dur)).collect();
        let moves: Vec<f64> = done.move_dur.iter().map(|d| us(*d)).collect();
        for e in &done.events {
            events_csv.push(format!("always,0,{:.3},{},{},{:.3},{}", ms_since(t0, e.t), e.class, e.injected, us(e.dur), e.lag_ms));
        }
        summary.push(format!("B always-on, {} s:", a.always_s));
        summary.push(format!("  {}", summ("key-down callback", &keys, "us")));
        summary.push(format!("  {}", summ("mouse click callback", &clicks, "us")));
        summary.push(format!("  {} (mouse moves seen: {}; the busiest callback)", summ("mouse move callback", &moves, "us"), done.move_n));
        let lags: Vec<f64> = done.events.iter().filter(|e| e.class != "mouse_up").map(|e| e.lag_ms as f64).collect();
        summary.push(format!("  {}", summ("key event lag (tick at callback minus event stamp)", &lags, "ms")));
        println!("   keys {}, clicks {}, moves {}", keys.len(), clicks.len(), done.move_n);

        // ---------- C: hooks only after paste ----------
        for round in 1..=a.rounds {
            println!("\nC round {round}/{}: open Notepad (or any text field) and CLICK INTO IT. In 8 s this program pastes text there with Ctrl+V.", a.rounds);
            println!("   Then: type a few letters, press Enter. Hooks are removed after Enter, or after {} s. Mode: {}", a.window_s, if a.hook_first { "hooks first, then paste" } else { "paste first, then hooks" });
            for n in (1..=8).rev() {
                print!("\r   {n} ...  ");
                let _ = std::io::stdout().flush();
                std::thread::sleep(Duration::from_secs(1));
            }
            println!();
            let fg = unsafe { GetForegroundWindow() };
            if let Err(e) = set_clipboard("m7 test paste") {
                println!("   clipboard: {e}");
                continue;
            }
            let (sess, t_paste, sent, t_active);
            if a.hook_first {
                let s = start_hooks();
                t_active = s.ready.t_mouse_done;
                t_paste = qpc();
                sent = send_ctrl_v();
                sess = s;
            } else {
                t_paste = qpc();
                sent = send_ctrl_v();
                let t_sent = qpc();
                let _ = t_sent;
                let s = start_hooks();
                t_active = s.ready.t_mouse_done;
                sess = s;
            }
            println!("   paste sent ({sent}/4 inputs), foreground hwnd {fg:#x}. Hooks ON. Type + Enter now.");
            let got_enter = sess.enter_rx.recv_timeout(Duration::from_secs(a.window_s)).is_ok();
            let t_enter = qpc();
            let (t_post, t_joined, done, _r, _) = stop_hooks(sess);
            let first_user = done.events.iter().find(|e| !e.injected).map(|e| ms_since(t_active, e.t));
            for e in &done.events {
                events_csv.push(format!("paste,{round},{:.3},{},{},{:.3},{}", ms_since(t_paste, e.t), e.class, e.injected, us(e.dur), e.lag_ms));
            }
            let calls: Vec<f64> = done.events.iter().map(|e| us(e.dur)).collect();
            summary.push(format!("C round {round} ({}): paste-to-hooks-active {:.3} ms; paste-to-Enter {:.1} ms (enter seen: {got_enter}); remove {:.3} ms; events {}; first non-injected event {} ms after hooks active; injected events seen: {}", if a.hook_first { "hook first" } else { "paste first" }, ms_since(t_paste, t_active), ms_since(t_paste, t_enter), ms_since(t_post, t_joined), done.events.len(), first_user.map(|f| format!("{f:.1}")).unwrap_or("n/a".into()), done.events.iter().filter(|e| e.injected).count()));
            summary.push(format!("  {}", summ("callback", &calls, "us")));
            println!("   round {round}: hooks active {:.3} ms after paste, enter seen {got_enter}, hooks removed in {:.3} ms.", ms_since(t_paste, t_active), ms_since(t_post, t_joined));
        }
    }

    std::fs::write(format!("{}-events.csv", a.out_prefix), events_csv.join("\n") + "\n").unwrap();
    summary.push("Reading: install/remove in ms must be small next to a dictation (seconds). Callbacks in us must stay far below the 300 ms system hook timeout; mouse move is the hot path.".into());
    std::fs::write(format!("{}-summary.txt", a.out_prefix), summary.join("\n") + "\n").unwrap();
    println!("\n{}", summary.join("\n"));
    println!("\nraw values: {0}-cycles.csv, {0}-events.csv, {0}-summary.txt", a.out_prefix);
}
