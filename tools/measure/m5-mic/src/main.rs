//! M5: microphone start delay (T5). Cold open against stream kept open.
//!
//! Same API level as the old app (audio.rs): cpal 0.15 -> WASAPI shared mode,
//! default_input_config(), build_input_stream(), play(). Cold = every step of a
//! recording start. Warm = stream already running, "start" is the next callback.
//!
//! Output: CSV with raw values (ms, f64) and `#` comment lines for meta and summary.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use std::io::Write;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct FileTime {
    lo: u32,
    hi: u32,
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn GetProcessTimes(h: isize, c: *mut FileTime, e: *mut FileTime, k: *mut FileTime, u: *mut FileTime) -> i32;
}
/// Process CPU time (kernel + user) in ms.
fn cpu_ms() -> f64 {
    let (mut c, mut e, mut k, mut u) = (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) };
    let t = |f: FileTime| (((f.hi as u64) << 32) | f.lo as u64) as f64 / 10_000.0; // 100 ns units
    t(k) + t(u)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

// ---- memory of this process (same method as spikes/m6/sample3.ps1: private WS = pages without the shared bit) ----
#[repr(C)]
#[derive(Default)]
struct PmcEx {
    cb: u32,
    page_faults: u32,
    peak_ws: usize,
    ws: usize,
    q1: usize,
    q2: usize,
    q3: usize,
    q4: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private_usage: usize,
}
#[link(name = "kernel32")]
extern "system" {
    fn K32QueryWorkingSet(h: isize, buf: *mut usize, cb: u32) -> i32;
    fn K32GetProcessMemoryInfo(h: isize, c: *mut PmcEx, cb: u32) -> i32;
}
/// (private working set KB, total working set KB, commit KB)
fn mem_kb() -> (u64, u64, u64) {
    unsafe {
        let h = GetCurrentProcess();
        let mut c = PmcEx::default();
        c.cb = std::mem::size_of::<PmcEx>() as u32;
        K32GetProcessMemoryInfo(h, &mut c, c.cb);
        let mut n = 262_144usize;
        let mut private = 0u64;
        loop {
            let mut buf = vec![0usize; n];
            if K32QueryWorkingSet(h, buf.as_mut_ptr(), (n * 8) as u32) != 0 {
                let entries = buf[0];
                private = buf[1..=entries].iter().filter(|e| **e & 0x100 == 0).count() as u64;
                break;
            }
            n *= 2;
            if n > 16_000_000 {
                break;
            }
        }
        (private * 4, c.ws as u64 / 1024, c.private_usage as u64 / 1024)
    }
}

// ---- sustain mode: the real always-open case ----
struct Ring {
    buf: Vec<i16>,
    pos: usize,
    filled: usize,
}
impl Ring {
    fn new(n: usize) -> Self {
        Ring { buf: vec![0; n.max(1)], pos: 0, filled: 0 }
    }
    #[inline]
    fn push(&mut self, s: i16) {
        self.buf[self.pos] = s;
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
        if self.filled < self.buf.len() {
            self.filled += 1;
        }
    }
    /// What a key press would copy: the last `filled` samples, oldest first.
    fn snapshot(&self) -> Vec<i16> {
        let mut out = Vec::with_capacity(self.filled);
        if self.filled == self.buf.len() {
            out.extend_from_slice(&self.buf[self.pos..]);
            out.extend_from_slice(&self.buf[..self.pos]);
        } else {
            out.extend_from_slice(&self.buf[..self.filled]);
        }
        out
    }
}
fn f2i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
}

#[derive(Clone, Copy)]
enum Mode {
    Empty,
    Ring { secs: u64, to16k: bool },
}

fn parse_variant(v: &str) -> Option<Option<Mode>> {
    // Some(None) = no stream at all
    match v {
        "none" => Some(None),
        "empty" => Some(Some(Mode::Empty)),
        "ring_native_2s" => Some(Some(Mode::Ring { secs: 2, to16k: false })),
        "ring_native_5s" => Some(Some(Mode::Ring { secs: 5, to16k: false })),
        "ring_16k_2s" => Some(Some(Mode::Ring { secs: 2, to16k: true })),
        "ring_16k_5s" => Some(Some(Mode::Ring { secs: 5, to16k: true })),
        _ => None,
    }
}

fn run_sustain(device: &cpal::Device, variant: &str, secs: u64, out_prefix: &str, note: &str) {
    let mode = parse_variant(variant).unwrap_or_else(|| {
        eprintln!("unknown variant {variant}; use none|empty|ring_native_2s|ring_native_5s|ring_16k_2s|ring_16k_5s");
        std::process::exit(2);
    });
    let dev_name = device.name().unwrap_or_default();
    let config = device.default_input_config().expect("default_input_config");
    let sc: StreamConfig = config.clone().into();
    let rate = sc.sample_rate.0;
    let channels = sc.channels as usize;
    println!("sustain variant={variant} device={dev_name} {rate} Hz {channels} ch, {secs} s");

    let (mem0_priv, mem0_ws, mem0_commit) = mem_kb(); // before ring and stream exist
    let ring_len = match mode {
        Some(Mode::Ring { secs: s, to16k }) => (if to16k { 16_000 } else { rate as u64 } * s) as usize,
        _ => 0,
    };
    let ring = Arc::new(Mutex::new(Ring::new(ring_len)));
    // (callback start ns since base, callback body ns)
    let cb_log: Arc<Mutex<Vec<(u64, u32)>>> = Arc::new(Mutex::new(Vec::with_capacity((secs as usize + 10) * 120)));
    let frames = Arc::new(AtomicU64::new(0));
    let peak_bits = Arc::new(AtomicU32::new(0));

    let base = Instant::now();
    let cpu_start;
    let wall_start;
    let mut stream_opt = None;

    if let Some(m) = mode {
        let (ring2, log2, frames2, peak2) = (ring.clone(), cb_log.clone(), frames.clone(), peak_bits.clone());
        let mut resample_pos = 0f64;
        let ratio = rate as f64 / 16_000.0;
        macro_rules! build {
            ($ty:ty, $conv:expr) => {
                device.build_input_stream(
                    &sc,
                    move |data: &[$ty], _| {
                        let t0 = Instant::now();
                        let started = base.elapsed().as_nanos() as u64;
                        frames2.fetch_add((data.len() / channels.max(1)) as u64, Ordering::Relaxed);
                        if let Mode::Ring { to16k, .. } = m {
                            let conv: fn(&$ty) -> f32 = $conv;
                            // same shape as the old app: allocate a mono Vec per callback
                            let ch = channels.max(1);
                            let mut mono = Vec::with_capacity(data.len() / ch);
                            let mut peak = 0f32;
                            for frame in data.chunks(ch) {
                                let mut sum = 0f32;
                                for s in frame {
                                    sum += conv(s);
                                }
                                let v = (sum / ch as f32).clamp(-1.0, 1.0);
                                if v.abs() > peak {
                                    peak = v.abs();
                                }
                                mono.push(v);
                            }
                            peak2.fetch_max(peak.to_bits(), Ordering::Relaxed);
                            if let Ok(mut r) = ring2.lock() {
                                if !to16k {
                                    for &s in &mono {
                                        r.push(f2i16(s));
                                    }
                                } else {
                                    let mut pos = resample_pos;
                                    while pos + 1.0 < mono.len() as f64 {
                                        let idx = pos.floor() as usize;
                                        let frac = pos - idx as f64;
                                        let s = (mono[idx] as f64 * (1.0 - frac) + mono[idx + 1] as f64 * frac) as f32;
                                        r.push(f2i16(s));
                                        pos += ratio;
                                    }
                                    resample_pos = pos - mono.len() as f64;
                                }
                            }
                        }
                        let dur = t0.elapsed().as_nanos() as u32;
                        if let Ok(mut l) = log2.lock() {
                            l.push((started, dur));
                        }
                    },
                    |e| eprintln!("stream error: {e}"),
                    None,
                )
            };
        }
        let stream = match config.sample_format() {
            SampleFormat::F32 => build!(f32, |s: &f32| *s),
            SampleFormat::I16 => build!(i16, |s: &i16| *s as f32 / 32768.0),
            SampleFormat::U16 => build!(u16, |s: &u16| (*s as f32 - 32768.0) / 32768.0),
            o => panic!("unsupported sample format {o:?}"),
        }
        .expect("build_input_stream");
        stream.play().expect("play");
        stream_opt = Some(stream);
    }
    std::thread::sleep(Duration::from_secs(2)); // settle: first buffers, ring fill start
    cpu_start = cpu_ms();
    wall_start = Instant::now();
    let frames_start = frames.load(Ordering::Relaxed);
    let log_start = cb_log.lock().unwrap().len();

    // every 5 s: what a key press would do (lock, copy ring), and one memory sample
    let mut snaps: Vec<f64> = Vec::new();
    let mut mem_samples: Vec<(u64, u64, u64)> = Vec::new();
    let mut next = Instant::now() + Duration::from_secs(5);
    while wall_start.elapsed() < Duration::from_secs(secs) {
        std::thread::sleep(Duration::from_millis(100));
        if Instant::now() >= next {
            next += Duration::from_secs(5);
            if ring_len > 0 {
                let t = Instant::now();
                let copy = ring.lock().unwrap().snapshot();
                let d = t.elapsed();
                std::hint::black_box(&copy);
                snaps.push(d.as_secs_f64() * 1e6);
            }
            mem_samples.push(mem_kb());
        }
    }
    let wall = wall_start.elapsed();
    let cpu_total = cpu_ms() - cpu_start;
    let frames_end = frames.load(Ordering::Relaxed);
    let (mem1_priv, mem1_ws, mem1_commit) = mem_kb();
    drop(stream_opt);

    let log: Vec<(u64, u32)> = cb_log.lock().unwrap()[log_start..].to_vec();
    let durs: Vec<f64> = log.iter().map(|x| x.1 as f64 / 1000.0).collect();
    let ints: Vec<f64> = log.windows(2).map(|w| (w[1].0 - w[0].0) as f64 / 1e6).collect();
    let med_int = pct(&ints, 0.5);
    let late = ints.iter().filter(|&&i| i > 2.0 * med_int).count();
    let max_int = pct(&ints, 1.0);
    let expected_frames = rate as f64 * wall.as_secs_f64();
    let got_frames = (frames_end - frames_start) as f64;
    let wall_min = wall.as_secs_f64() / 60.0;
    let max_priv = mem_samples.iter().map(|m| m.0).chain([mem1_priv]).max().unwrap_or(0);
    let max_commit = mem_samples.iter().map(|m| m.2).chain([mem1_commit]).max().unwrap_or(0);

    let mut s: Vec<String> = Vec::new();
    s.push(format!("M5 sustain: variant={variant} device={dev_name} {rate} Hz {channels} ch, window {:.1} s", wall.as_secs_f64()));
    s.push(format!("note: {note}"));
    s.push(format!("cpu: {:.1} ms CPU total = {:.1} ms per minute = {:.4} % of one core (whole process, main thread only sleeps and copies the ring every 5 s)", cpu_total, cpu_total / wall_min, cpu_total / ms(wall) * 100.0));
    s.push(format!("memory before stream: private WS {mem0_priv} KB, total WS {mem0_ws} KB, commit {mem0_commit} KB"));
    s.push(format!("memory at end:        private WS {mem1_priv} KB, total WS {mem1_ws} KB, commit {mem1_commit} KB; max over run: private WS {max_priv} KB, commit {max_commit} KB"));
    s.push(format!("ring: {} samples = {} KB", ring_len, ring_len * 2 / 1024));
    if !durs.is_empty() {
        s.push(format!("callback body: n={} median={:.2} p95={:.2} max={:.2} (us)", durs.len(), pct(&durs, 0.5), pct(&durs, 0.95), pct(&durs, 1.0)));
        s.push(format!("callback interval: median={:.3} p95={:.3} max={:.3} (ms); intervals above 2x median: {} of {}", med_int, pct(&ints, 0.95), max_int, late, ints.len()));
        s.push(format!("frames delivered {} vs expected {:.0} for the wall time: ratio {:.5}", got_frames, expected_frames, got_frames / expected_frames));
    }
    if !snaps.is_empty() {
        s.push(format!("ring snapshot (lock + copy, what a key press does): n={} median={:.1} max={:.1} (us)", snaps.len(), pct(&snaps, 0.5), pct(&snaps, 1.0)));
    }
    let mut csv = String::from("t_ms,callback_body_us\n");
    for (t, d) in &log {
        csv.push_str(&format!("{:.3},{:.3}\n", *t as f64 / 1e6, *d as f64 / 1000.0));
    }
    let _ = std::fs::create_dir_all(out_prefix.rsplit_once(['/', '\\']).map(|x| x.0).unwrap_or("."));
    std::fs::write(format!("{out_prefix}-{variant}.csv"), csv).unwrap();
    std::fs::write(format!("{out_prefix}-{variant}-summary.txt"), s.join("\n") + "\n").unwrap();
    println!("{}", s.join("\n"));
    println!("raw values: {out_prefix}-{variant}.csv");
}

struct Args {
    sustain: Option<String>,
    secs: u64,
    list: bool,
    device: Option<String>,
    cold: usize,
    gaps: Vec<u64>,
    warm: usize,
    idle_s: u64,
    out: String,
    dry: bool,
    note: String,
}

fn parse_args() -> Args {
    let mut a = Args {
        sustain: None,
        secs: 120,
        list: false,
        device: None,
        cold: 10,
        gaps: vec![500, 10_000],
        warm: 20,
        idle_s: 20,
        out: String::new(),
        dry: false,
        note: String::new(),
    };
    let v: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < v.len() {
        let next = |i: &mut usize| {
            *i += 1;
            v.get(*i).cloned().unwrap_or_default()
        };
        match v[i].as_str() {
            "--list" => a.list = true,
            "--dry-run" => a.dry = true,
            "--sustain" => a.sustain = Some(next(&mut i)),
            "--secs" => a.secs = next(&mut i).parse().unwrap_or(120),
            "--device" => a.device = Some(next(&mut i)),
            "--cold" => a.cold = next(&mut i).parse().unwrap_or(10),
            "--warm" => a.warm = next(&mut i).parse().unwrap_or(20),
            "--idle-s" => a.idle_s = next(&mut i).parse().unwrap_or(20),
            "--gaps" => a.gaps = next(&mut i).split(',').filter_map(|s| s.trim().parse().ok()).collect(),
            "--out" => a.out = next(&mut i),
            "--note" => a.note = next(&mut i),
            "-h" | "--help" => {
                println!("m5-mic [--list] [--device SUBSTR] [--cold N] [--gaps 500,10000] [--warm N] [--idle-s S] [--out FILE] [--dry-run] [--note TEXT] [--sustain VARIANT --secs N --out PREFIX]");
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    if a.dry {
        a.cold = 1;
        a.gaps = vec![300];
        a.warm = 2;
        a.idle_s = 1;
    }
    a
}

fn resolve_device(host: &cpal::Host, want: &Option<String>) -> Option<cpal::Device> {
    if let Some(sub) = want {
        let sub = sub.to_lowercase();
        if let Ok(inputs) = host.input_devices() {
            for d in inputs {
                if d.name().map(|n| n.to_lowercase().contains(&sub)).unwrap_or(false) {
                    return Some(d);
                }
            }
        }
        return None;
    }
    host.default_input_device()
}

struct Opened {
    stream: cpal::Stream,
    first_ns: Arc<AtomicU64>,
    peak_bits: Arc<AtomicU32>,
    cb_times: Arc<Mutex<Vec<u64>>>,
    frames_first: Arc<AtomicU64>,
    t_build: Duration,
    t_play: Duration,
    base: Instant,
}

/// Build + play, the same steps as audio.rs start_recording_with_settings.
/// `base` is t0 of the "start request"; all stamps are relative to it.
fn open_stream(device: &cpal::Device, base: Instant, record_all: bool) -> Result<(Opened, Duration, Duration), String> {
    let t = Instant::now();
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let t_cfg = t.elapsed();
    let fmt = config.sample_format();
    let sc: StreamConfig = config.clone().into();
    let channels = sc.channels as usize;

    let first_ns = Arc::new(AtomicU64::new(0));
    let peak_bits = Arc::new(AtomicU32::new(0));
    let frames_first = Arc::new(AtomicU64::new(0));
    let cb_times = Arc::new(Mutex::new(Vec::<u64>::new()));
    let (f2, p2, fr2, c2) = (first_ns.clone(), peak_bits.clone(), frames_first.clone(), cb_times.clone());

    macro_rules! build {
        ($ty:ty, $conv:expr) => {
            device.build_input_stream(
                &sc,
                move |data: &[$ty], _| {
                    let n = base.elapsed().as_nanos() as u64 + 1;
                    let _ = f2.compare_exchange(0, n, Ordering::AcqRel, Ordering::Acquire);
                    if record_all {
                        if let Ok(mut g) = c2.lock() {
                            g.push(n);
                        }
                    }
                    let conv: fn(&$ty) -> f32 = $conv;
                    let mut peak = 0f32;
                    for s in data {
                        let a = conv(s).abs();
                        if a > peak {
                            peak = a;
                        }
                    }
                    p2.fetch_max(peak.to_bits(), Ordering::Relaxed);
                    let _ = fr2.compare_exchange(0, (data.len() / channels.max(1)) as u64, Ordering::AcqRel, Ordering::Acquire);
                },
                |e| eprintln!("stream error: {e}"),
                None,
            )
        };
    }
    let tb = Instant::now();
    let stream = match fmt {
        SampleFormat::F32 => build!(f32, |s: &f32| *s),
        SampleFormat::I16 => build!(i16, |s: &i16| *s as f32 / 32768.0),
        SampleFormat::U16 => build!(u16, |s: &u16| (*s as f32 - 32768.0) / 32768.0),
        other => return Err(format!("unsupported sample format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    let t_build = tb.elapsed();
    let tp = Instant::now();
    stream.play().map_err(|e| e.to_string())?;
    let t_play = tp.elapsed();
    Ok((
        Opened { stream, first_ns, peak_bits, cb_times, frames_first, t_build, t_play, base },
        t_cfg,
        Duration::ZERO,
    ))
}

fn wait_first(o: &Opened, timeout: Duration) -> Option<f64> {
    let t = Instant::now();
    while t.elapsed() < timeout {
        let n = o.first_ns.load(Ordering::Acquire);
        if n != 0 {
            return Some((n - 1) as f64 / 1e6);
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    None
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let idx = ((s.len() - 1) as f64 * p).round() as usize;
    s[idx]
}

fn summ(name: &str, v: &[f64]) -> String {
    format!(
        "# {name}: n={} min={:.2} median={:.2} p95={:.2} max={:.2} (ms)",
        v.len(),
        pct(v, 0.0),
        pct(v, 0.5),
        pct(v, 0.95),
        pct(v, 1.0)
    )
}

fn main() {
    let a = parse_args();
    let host = cpal::default_host();

    if a.list {
        println!("host: {:?}", host.id());
        let def = host.default_input_device().and_then(|d| d.name().ok()).unwrap_or_default();
        println!("default input: {def}");
        if let Ok(inputs) = host.input_devices() {
            for d in inputs {
                let n = d.name().unwrap_or_default();
                let cfg = d.default_input_config().map(|c| format!("{} Hz, {} ch, {:?}", c.sample_rate().0, c.channels(), c.sample_format())).unwrap_or_else(|e| format!("no config: {e}"));
                println!("  {n}  [{cfg}]");
            }
        }
        return;
    }

    let device = match resolve_device(&host, &a.device) {
        Some(d) => d,
        None => {
            eprintln!("no input device found");
            std::process::exit(1);
        }
    };
    if let Some(v) = a.sustain.clone() {
        let secs = if a.dry { 3 } else { a.secs };
        let prefix = if a.out.is_empty() { "m5-sustain".to_string() } else { a.out.clone() };
        run_sustain(&device, &v, secs, &prefix, &a.note);
        return;
    }
    let dev_name = device.name().unwrap_or_default();
    let cfg = device.default_input_config().expect("default_input_config");
    let stamp = std::process::Command::new("cmd").args(["/C", "echo %DATE% %TIME%"]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();

    let out_path = if a.out.is_empty() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        format!("m5-{}{}.csv", if a.dry { "dryrun-" } else { "" }, t)
    } else {
        a.out.clone()
    };
    if let Some(parent) = std::path::Path::new(&out_path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("# M5 microphone start delay{}", if a.dry { "  DRY RUN, NOT A TIMING RESULT" } else { "" }));
    lines.push(format!("# date: {stamp}"));
    lines.push(format!("# host: {:?}", host.id()));
    lines.push(format!("# device: {dev_name}"));
    lines.push(format!("# config: {} Hz, {} ch, {:?}, buffer {:?}", cfg.sample_rate().0, cfg.channels(), cfg.sample_format(), cfg.buffer_size()));
    lines.push(format!("# note: {}", a.note));
    lines.push("kind,rep,gap_ms,config_ms,build_ms,play_ms,first_cb_ms,drop_ms,peak,frames_first_cb,status".into());

    println!("device: {dev_name}");
    println!("cold: {} reps per gap {:?}; warm: {} reps; idle {} s", a.cold, a.gaps, a.warm, a.idle_s);

    // ---- cold ----
    let mut cold_by_gap: Vec<(u64, Vec<f64>)> = Vec::new();
    for &gap in &a.gaps {
        let mut firsts = Vec::new();
        for rep in 0..a.cold + 1 {
            // rep 0 is a throwaway: the very first open in a process also pays one-time init.
            let base = Instant::now();
            let res = open_stream(&device, base, false);
            let (kind, status);
            match res {
                Ok((o, t_cfg, _)) => {
                    let first = wait_first(&o, Duration::from_secs(5));
                    std::thread::sleep(Duration::from_millis(200)); // peak window
                    let peak = f32::from_bits(o.peak_bits.load(Ordering::Relaxed));
                    let frames = o.frames_first.load(Ordering::Relaxed);
                    let (tb, tp) = (o.t_build, o.t_play);
                    let td = Instant::now();
                    drop(o.stream);
                    let drop_ms = ms(td.elapsed());
                    kind = if rep == 0 { "cold_warmup" } else { "cold" };
                    status = if first.is_none() { "timeout" } else if peak == 0.0 { "ok_silent" } else { "ok" };
                    let f = first.unwrap_or(-1.0);
                    if rep > 0 {
                        if let Some(v) = first {
                            firsts.push(v);
                        }
                    }
                    lines.push(format!("{kind},{rep},{gap},{:.3},{:.3},{:.3},{:.3},{:.3},{:.6},{frames},{status}", ms(t_cfg), ms(tb), ms(tp), f, drop_ms, peak));
                    println!("cold gap={gap} rep={rep}: build {:.1} play {:.1} first_cb {:.1} ms  [{status}]", ms(tb), ms(tp), f);
                    let _ = o.base;
                    let _ = o.cb_times;
                }
                Err(e) => {
                    lines.push(format!("cold,{rep},{gap},,,,,,,,error: {e}"));
                    println!("cold gap={gap} rep={rep}: ERROR {e}");
                }
            }
            std::thread::sleep(Duration::from_millis(gap));
        }
        cold_by_gap.push((gap, firsts));
    }

    // ---- warm ----
    println!("warm: opening stream, keeping it open ...");
    let base = Instant::now();
    let mut warm_vals = Vec::new();
    let mut intervals = Vec::new();
    let mut cpu_pct = f64::NAN;
    match open_stream(&device, base, true) {
        Ok((o, _, _)) => {
            let _ = wait_first(&o, Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(500));
            // pseudo random request times so we do not lock onto the buffer phase
            let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
            let mut requests = Vec::new();
            for _ in 0..a.warm {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let wait = 300 + (seed >> 33) % 400;
                std::thread::sleep(Duration::from_millis(wait));
                requests.push(base.elapsed().as_nanos() as u64);
            }
            // idle phase for CPU cost
            let (c0, w0) = (cpu_ms(), Instant::now());
            std::thread::sleep(Duration::from_secs(a.idle_s));
            let (c1, w1) = (cpu_ms(), w0.elapsed());
            cpu_pct = (c1 - c0) / ms(w1) * 100.0;
            std::thread::sleep(Duration::from_millis(100));
            let cb = o.cb_times.lock().unwrap().clone();
            for w in cb.windows(2) {
                intervals.push((w[1] - w[0]) as f64 / 1e6);
            }
            for (i, r) in requests.iter().enumerate() {
                match cb.iter().find(|&&t| t >= *r) {
                    Some(t) => {
                        let d = (*t - *r) as f64 / 1e6;
                        warm_vals.push(d);
                        lines.push(format!("warm,{},,,,,{:.3},,{:.6},{},ok", i + 1, d, f32::from_bits(o.peak_bits.load(Ordering::Relaxed)), o.frames_first.load(Ordering::Relaxed)));
                    }
                    None => lines.push(format!("warm,{},,,,,,,,,no_callback_after_request", i + 1)),
                }
            }
            drop(o.stream);
        }
        Err(e) => lines.push(format!("warm,0,,,,,,,,,error: {e}")),
    }

    // ---- summary ----
    lines.push("# ---- summary (cold first_cb_ms: build+play+wait until first audio callback; warm first_cb_ms: request until next callback) ----".into());
    for (gap, v) in &cold_by_gap {
        lines.push(summ(&format!("cold gap={gap} ms first_cb"), v));
    }
    lines.push(summ("warm request->next callback", &warm_vals));
    lines.push(summ("warm callback interval", &intervals));
    lines.push(format!("# process CPU while stream open and idle: {:.3} % of one core over {} s (callback only stores a timestamp and a peak)", cpu_pct, a.idle_s));
    if a.dry {
        lines.push("# DRY RUN: 1 rep, short gap. Do not read these numbers as a measurement.".into());
    }

    let mut f = std::fs::File::create(&out_path).expect("create out file");
    for l in &lines {
        writeln!(f, "{l}").unwrap();
    }
    println!();
    for l in lines.iter().filter(|l| l.starts_with("# ") && (l.contains("n=") || l.contains("CPU") || l.contains("DRY"))) {
        println!("{l}");
    }
    println!("raw values: {out_path}");
}
