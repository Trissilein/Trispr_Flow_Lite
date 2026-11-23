//! Microphone capture (cpal 0.15, WASAPI shared mode), ring-buffer pre-roll,
//! grace time and resampling to 16 kHz mono.
//!
//! Mode A (always open): the stream runs all the time and fills a ring of
//! `preroll_ms`; a key press turns the ring into the start of the take.
//! Mode B (push-to-talk): the stream opens on the key press, no pre-roll.
//! Both: after release the stream keeps recording for `grace_ms`.
//!
//! A cpal stream is not `Send`, so one audio thread owns it and takes
//! commands over a channel. It blocks on the channel: no timer at idle.

use crate::core::settings::MicMode;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const TARGET_RATE: u32 = 16_000;

// ---------------------------------------------------------------- ring buffer

/// Pre-roll ring plus the running take. Pure, tested without a device.
#[derive(Debug, Default)]
pub struct Recorder {
    ring: VecDeque<f32>,
    ring_cap: usize,
    take: Option<Vec<f32>>,
}

impl Recorder {
    pub fn new(ring_cap: usize) -> Self {
        Self {
            ring: VecDeque::with_capacity(ring_cap),
            ring_cap,
            take: None,
        }
    }

    pub fn set_ring_capacity(&mut self, cap: usize) {
        self.ring_cap = cap;
        while self.ring.len() > cap {
            self.ring.pop_front();
        }
    }

    pub fn push(&mut self, mono: &[f32]) {
        if let Some(take) = &mut self.take {
            take.extend_from_slice(mono);
            return;
        }
        if self.ring_cap == 0 {
            return;
        }
        let keep = mono.len().min(self.ring_cap);
        let overflow = (self.ring.len() + keep).saturating_sub(self.ring_cap);
        self.ring.drain(..overflow);
        self.ring.extend(&mono[mono.len() - keep..]);
    }

    /// Start a take; the ring content becomes its first samples.
    pub fn start(&mut self) {
        let pre: Vec<f32> = self.ring.drain(..).collect();
        self.take = Some(pre);
    }

    /// What a take started now would hold: the running take, or the ring.
    pub fn snapshot(&self) -> Vec<f32> {
        match &self.take {
            Some(t) => t.clone(),
            None => self.ring.iter().copied().collect(),
        }
    }

    /// Reserve room in the running take so the callback does not reallocate.
    pub fn reserve_take(&mut self, samples: usize) {
        if let Some(t) = &mut self.take {
            t.reserve(samples.saturating_sub(t.len()));
        }
    }

    /// End the take and return it. The ring starts empty again.
    pub fn finish(&mut self) -> Vec<f32> {
        self.take.take().unwrap_or_default()
    }

    pub fn is_recording(&self) -> bool {
        self.take.is_some()
    }

    #[cfg(test)]
    pub fn ring_len(&self) -> usize {
        self.ring.len()
    }
}

// ----------------------------------------------------------------- resampling

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Windowed-sinc FIR (Blackman, 8 zero crossings per side) for a rational
/// ratio, one precomputed filter per phase. 48 kHz -> 16 kHz is plain 3:1
/// decimation; 44.1 kHz uses 160 phases.
struct Bank {
    l: usize,
    m: usize,
    hw: usize,
    taps: usize,
    w: Vec<f32>,
}

impl Bank {
    fn new(from: u32, to: u32) -> Self {
        let g = gcd(from, to);
        let (l, m) = ((to / g) as usize, (from / g) as usize);
        // Cutoff at 90 % of the lower Nyquist, in cycles per input sample.
        let fc = 0.45 * from.min(to) as f64 / from as f64;
        let hw = (8.0 / (2.0 * fc)).ceil() as usize; // half width in input samples
        let taps = 2 * hw;
        let mut w = vec![0f32; l * taps];
        for p in 0..l {
            let frac = p as f64 / l as f64;
            let row = &mut w[p * taps..(p + 1) * taps];
            let mut sum = 0.0;
            for (k, v) in row.iter_mut().enumerate() {
                let d = frac + hw as f64 - 1.0 - k as f64; // distance in input samples
                let x = 2.0 * fc * d;
                let sinc = if x.abs() < 1e-12 {
                    1.0
                } else {
                    (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                };
                let r = (d / hw as f64).clamp(-1.0, 1.0);
                let win = 0.42
                    + 0.5 * (std::f64::consts::PI * r).cos()
                    + 0.08 * (2.0 * std::f64::consts::PI * r).cos();
                *v = (sinc * win) as f32;
                sum += sinc * win;
            }
            for v in row.iter_mut() {
                *v /= sum as f32;
            }
        }
        Self { l, m, hw, taps, w }
    }

    /// Last input index (absolute) that output `i` reads.
    #[allow(dead_code)] // module API, used from wave 3 on
    fn last_input(&self, i: usize) -> usize {
        i * self.m / self.l + self.hw
    }

    /// Output sample `i`; `input[0]` has the absolute index `offset`.
    /// Samples outside `input` count as 0.
    fn out(&self, i: usize, input: &[f32], offset: usize) -> f32 {
        let pos = i * self.m;
        let phase = pos % self.l;
        let row = &self.w[phase * self.taps..(phase + 1) * self.taps];
        let start = (pos / self.l) as isize - self.hw as isize + 1 - offset as isize;
        let n = input.len() as isize;
        if start >= 0 && start + self.taps as isize <= n {
            let s = &input[start as usize..start as usize + self.taps];
            return s.iter().zip(row).map(|(a, b)| a * b).sum();
        }
        let mut acc = 0f32;
        for (k, w) in row.iter().enumerate() {
            let j = start + k as isize;
            if (0..n).contains(&j) {
                acc += input[j as usize] * w;
            }
        }
        acc
    }
}

/// Resample a whole take.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    let bank = Bank::new(from, to);
    let out_len = (input.len() * bank.l).div_ceil(bank.m);
    (0..out_len).map(|i| bank.out(i, input, 0)).collect()
}

/// The same filter for a running stream (capture tap): outputs are produced
/// once their input is complete, so chunk borders leave no seams.
#[allow(dead_code)] // module API, used from wave 3 on
pub struct StreamResampler {
    bank: Option<Bank>,
    buf: Vec<f32>,
    offset: usize,
    received: usize,
    next: usize,
}

#[allow(dead_code)] // module API, used from wave 3 on
impl StreamResampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self {
            bank: (from != to && from > 0 && to > 0).then(|| Bank::new(from, to)),
            buf: Vec::new(),
            offset: 0,
            received: 0,
            next: 0,
        }
    }

    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let Some(bank) = &self.bank else {
            out.extend_from_slice(input);
            return;
        };
        self.buf.extend_from_slice(input);
        self.received += input.len();
        while bank.last_input(self.next) < self.received {
            out.push(bank.out(self.next, &self.buf, self.offset));
            self.next += 1;
        }
        let keep_from = (self.next * bank.m / bank.l + 1).saturating_sub(bank.hw);
        if keep_from > self.offset {
            self.buf.drain(..keep_from - self.offset);
            self.offset = keep_from;
        }
    }
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// A 30 ms window counts as voiced when it is louder than -40 dBFS and
/// crosses zero rarely: voiced speech (vowels, nasals) crosses at its
/// pitch and formants, under 20 % of samples at 16 kHz; rustling, breath
/// and other broadband noise crosses at 30 to 50 %.
pub const VOICED_RMS: f32 = 0.01;
pub const VOICED_MAX_ZCR: f32 = 0.2;

/// Milliseconds of voice-like sound in 16 kHz audio. Used where no key hold
/// tells how long someone spoke (takes started by a module).
pub fn voiced_ms(samples: &[f32]) -> u64 {
    let window = TARGET_RATE as usize * 30 / 1000;
    let voiced = samples
        .chunks_exact(window)
        .filter(|w| {
            let crossings = w
                .windows(2)
                .filter(|p| (p[0] >= 0.0) != (p[1] >= 0.0))
                .count();
            rms(w) > VOICED_RMS && (crossings as f32 / window as f32) < VOICED_MAX_ZCR
        })
        .count();
    voiced as u64 * 30
}

/// Loudest window's RMS. Pre-roll silence does not dilute it.
pub fn peak_window_rms(samples: &[f32], window: usize) -> f32 {
    samples.chunks(window.max(1)).map(rms).fold(0.0, f32::max)
}

// -------------------------------------------------------------------- capture

#[derive(Clone, Debug, PartialEq)]
pub struct AudioConfig {
    pub mode: MicMode,
    pub device: Option<String>,
    pub preroll_ms: u32,
}

/// One finished take, ready for the engine.
#[derive(Clone, Debug, Default)]
pub struct Captured {
    /// 16 kHz mono.
    pub samples: Vec<f32>,
    pub peak_rms: f32,
    /// Time with voice-like sound (see `voiced_ms`).
    pub voiced_ms: u64,
}

impl Captured {
    pub fn from_device(samples: &[f32], rate: u32) -> Self {
        let samples = resample(samples, rate, TARGET_RATE);
        let peak_rms = peak_window_rms(&samples, (TARGET_RATE as usize * 30) / 1000);
        let voiced_ms = voiced_ms(&samples);
        Self {
            samples,
            peak_rms,
            voiced_ms,
        }
    }

    pub fn duration_ms(&self) -> u64 {
        self.samples.len() as u64 * 1000 / TARGET_RATE as u64
    }
}

/// What `get_status` shows about the microphone.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MicInfo {
    /// Name of the open (or last opened) device.
    pub device: Option<String>,
    pub rate: u32,
    /// Stream open right now (mode A always, mode B only while recording).
    pub open: bool,
    /// Open for more than half a second and every sample so far was 0.
    pub silent: bool,
}

/// Device-rate chunks for the tap thread; bounded, dropped when full.
#[allow(dead_code)] // module API, used from wave 3 on
const TAP_QUEUE: usize = 64;
/// Sequence number, device rate and one mono chunk at that rate.
type RateChunk = (u64, u32, Vec<f32>);
/// A tap subscriber, the first chunk it wants (older ones are in its
/// backlog) and its id (for `TapCloser`).
type Subscriber = (SyncSender<Arc<[f32]>>, u64, u64);

/// Ends one tap subscription: the receiver's blocked `recv` returns at once
/// (disconnected). Also closes when dropped.
pub struct TapCloser {
    shared: std::sync::Weak<Shared>,
    id: u64,
}

impl TapCloser {
    pub fn close(&self) {
        if let Some(sh) = self.shared.upgrade() {
            sh.subscribers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(_, _, id)| *id != self.id);
        }
    }
}

impl Drop for TapCloser {
    fn drop(&mut self) {
        self.close();
    }
}
/// Reserved per take so the callback rarely grows the buffer (30 s).
const TAKE_RESERVE_S: usize = 30;

struct Shared {
    recorder: Mutex<Recorder>,
    rate: AtomicU32,
    level: AtomicU32,
    broken: AtomicBool,
    open: AtomicBool,
    device: Mutex<Option<String>>,
    /// Loudest absolute sample since the stream opened (f32 bits; positive
    /// floats order like their bits).
    peak: AtomicU32,
    frames: AtomicU64,
    /// Fast path: false means no tap subscriber, the callback skips the tap.
    tapping: AtomicBool,
    /// Microphone test: level without a take (settings window open).
    metering: AtomicBool,
    tap_tx: Mutex<Option<SyncSender<RateChunk>>>,
    subscribers: Mutex<Vec<Subscriber>>,
    /// Counts chunks under the recorder lock, so a subscriber can start
    /// exactly where its backlog ends (`tap_take`).
    seq: AtomicU64,
    next_tap: AtomicU64,
    /// Microphone boost (`mic_gain_db`) and the samples it clipped this take.
    gain_db: AtomicI32,
    clipped: AtomicU64,
}

/// Boost `samples` by `db` in place. Hard clipping at full scale, counted:
/// below full scale the signal stays linear (+6 dB doubles it, 0 dB leaves
/// it bit for bit), and Whisper gets 16-bit PCM, which cannot hold more.
/// Returns the number of clipped samples.
pub fn apply_gain(samples: &mut [f32], db: i32) -> u64 {
    if db == 0 {
        return 0;
    }
    let g = 10f32.powf(db as f32 / 20.0);
    let mut clipped = 0;
    for s in samples {
        let v = *s * g;
        clipped += u64::from(v.abs() > 1.0);
        *s = v.clamp(-1.0, 1.0);
    }
    clipped
}

impl Shared {
    fn push(&self, mono: &mut [f32]) {
        let clipped = apply_gain(mono, self.gain_db.load(Ordering::Relaxed));
        if clipped > 0 {
            self.clipped.fetch_add(clipped, Ordering::Relaxed);
        }
        let peak = mono.iter().fold(0f32, |m, v| m.max(v.abs()));
        let seq = {
            let mut r = self.recorder.lock().unwrap_or_else(|e| e.into_inner());
            r.push(mono);
            if r.is_recording() || self.metering.load(Ordering::Relaxed) {
                self.level.store(rms(mono).to_bits(), Ordering::Relaxed);
            }
            self.seq.fetch_add(1, Ordering::Relaxed)
        };
        self.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
        self.frames.fetch_add(mono.len() as u64, Ordering::Relaxed);
        if self.tapping.load(Ordering::Relaxed) {
            if let Ok(tx) = self.tap_tx.try_lock() {
                if let Some(tx) = tx.as_ref() {
                    let rate = self.rate.load(Ordering::Relaxed);
                    let _ = tx.try_send((seq, rate, mono.to_vec()));
                }
            }
        }
    }

    fn mic_info(&self) -> MicInfo {
        let rate = self.rate.load(Ordering::Relaxed);
        let open = self.open.load(Ordering::Relaxed);
        MicInfo {
            device: self
                .device
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            rate,
            open,
            silent: open
                && self.frames.load(Ordering::Relaxed) > rate as u64 / 2
                && self.peak.load(Ordering::Relaxed) == 0,
        }
    }
}

/// Resamples tapped chunks to 16 kHz and hands them to every subscriber.
fn tap_thread(shared: Arc<Shared>, rx: Receiver<RateChunk>) {
    let mut resampler: Option<(u32, StreamResampler)> = None;
    let mut out = Vec::new();
    while let Ok((seq, rate, chunk)) = rx.recv() {
        if resampler.as_ref().map(|(r, _)| *r) != Some(rate) {
            resampler = Some((rate, StreamResampler::new(rate, TARGET_RATE)));
        }
        out.clear();
        if let Some((_, r)) = resampler.as_mut() {
            r.push(&chunk, &mut out);
        }
        if out.is_empty() {
            continue;
        }
        let frame: Arc<[f32]> = Arc::from(out.as_slice());
        let mut subs = shared.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        // A full subscriber misses this frame; a dropped receiver leaves.
        subs.retain(|(s, from, _)| {
            seq < *from
                || !matches!(
                    s.try_send(frame.clone()),
                    Err(TrySendError::Disconnected(_))
                )
        });
        if subs.is_empty() {
            shared.tapping.store(false, Ordering::Relaxed);
        }
    }
}

enum Cmd {
    Configure(AudioConfig),
    Start(Sender<Result<(), String>>),
    Finish(u32, Sender<Result<Captured, String>>),
    Cancel,
    Meter(bool),
}

pub struct Capture {
    tx: Mutex<Sender<Cmd>>,
    shared: Arc<Shared>,
}

impl Capture {
    pub fn spawn(config: AudioConfig) -> Arc<Self> {
        Self::spawn_with(config, None)
    }

    /// Test and self-test source instead of a microphone: `samples` (mono,
    /// `rate`) are delivered in real time, 10 ms per chunk, through the same
    /// path as the device callback (ring, take, level, tap). Like a device in
    /// mode B, nothing arrives while the "stream" is closed. The feed ends
    /// after the last sample; returns when it is done via `fed`.
    pub fn spawn_fed(
        config: AudioConfig,
        samples: Vec<f32>,
        rate: u32,
    ) -> (Arc<Self>, Receiver<()>) {
        let cap = Self::spawn_with(config, Some(rate));
        let (done, fed) = channel();
        let shared = cap.shared.clone();
        let feeder = move || {
            let chunk = (rate as usize / 100).max(1);
            let start = std::time::Instant::now();
            for (i, c) in samples.chunks(chunk).enumerate() {
                let due = start + Duration::from_millis(10 * i as u64);
                if let Some(wait) = due.checked_duration_since(std::time::Instant::now()) {
                    std::thread::sleep(wait);
                }
                if shared.open.load(Ordering::Relaxed) {
                    shared.push(&mut c.to_vec());
                }
            }
            let _ = done.send(());
        };
        if let Err(e) = std::thread::Builder::new()
            .name("audio-feed".into())
            .spawn(feeder)
        {
            log::error!("audio: cannot spawn the test feed: {e}");
        }
        (cap, fed)
    }

    fn spawn_with(config: AudioConfig, fed_rate: Option<u32>) -> Arc<Self> {
        let shared = Arc::new(Shared {
            recorder: Mutex::new(Recorder::new(0)),
            rate: AtomicU32::new(fed_rate.unwrap_or(0)),
            level: AtomicU32::new(0),
            broken: AtomicBool::new(false),
            open: AtomicBool::new(false),
            device: Mutex::new(None),
            peak: AtomicU32::new(0),
            frames: AtomicU64::new(0),
            tapping: AtomicBool::new(false),
            metering: AtomicBool::new(false),
            tap_tx: Mutex::new(None),
            subscribers: Mutex::new(Vec::new()),
            seq: AtomicU64::new(0),
            next_tap: AtomicU64::new(1),
            gain_db: AtomicI32::new(0),
            clipped: AtomicU64::new(0),
        });
        let (tx, rx) = channel::<Cmd>();
        let s = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                let mut worker = Worker {
                    shared: s,
                    config,
                    stream: None,
                    pending: None,
                    fed: fed_rate.is_some(),
                };
                worker.apply_mode();
                while let Ok(cmd) = rx.recv() {
                    worker.handle(cmd);
                }
            });
        if let Err(e) = spawned {
            // Every later call then answers "audio thread gone".
            log::error!("audio: cannot spawn the audio thread: {e}");
        }
        Arc::new(Self {
            tx: Mutex::new(tx),
            shared,
        })
    }

    fn send(&self, cmd: Cmd) {
        let _ = self.tx.lock().unwrap_or_else(|e| e.into_inner()).send(cmd);
    }

    pub fn configure(&self, config: AudioConfig) {
        self.send(Cmd::Configure(config));
    }

    pub fn start(&self) -> Result<(), String> {
        let (tx, rx) = channel();
        self.send(Cmd::Start(tx));
        rx.recv().map_err(|_| "audio thread gone".to_string())?
    }

    /// Records `grace_ms` more, then returns the take resampled to 16 kHz.
    pub fn finish(&self, grace_ms: u32) -> Result<Captured, String> {
        let (tx, rx) = channel();
        self.send(Cmd::Finish(grace_ms, tx));
        rx.recv().map_err(|_| "audio thread gone".to_string())?
    }

    pub fn cancel(&self) {
        self.send(Cmd::Cancel);
    }

    /// Microphone test: `level` follows the microphone without a take. In
    /// mode B the stream opens for the test and closes when it ends.
    pub fn meter(&self, on: bool) {
        self.shared.metering.store(on, Ordering::Relaxed);
        self.send(Cmd::Meter(on));
    }

    /// Microphone boost for everything from the next buffer on (level,
    /// microphone test, take, tap).
    pub fn set_gain_db(&self, db: i32) {
        self.shared.gain_db.store(db, Ordering::Relaxed);
    }

    pub fn metering(&self) -> bool {
        self.shared.metering.load(Ordering::Relaxed)
    }

    /// Level of the last callback while recording, 0..1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Ordering::Relaxed))
    }

    pub fn mic_info(&self) -> MicInfo {
        self.shared.mic_info()
    }

    /// Live 16 kHz mono frames (about 10 ms each) for VAD or a live transcript.
    /// Frames flow while the stream is open: always in mode A, only during a
    /// take in mode B. The channel holds `capacity` frames; when the receiver
    /// falls behind, new frames are dropped. Dropping the receiver ends the
    /// subscription; without subscribers the callback does no extra work.
    #[allow(dead_code)] // module API (vad)
    pub fn tap(&self, capacity: usize) -> Receiver<Arc<[f32]>> {
        self.subscribe(capacity, false).0
    }

    /// `tap` with a closer: `close()` (or dropping it) disconnects the
    /// receiver at once, so a thread blocked in `recv` wakes up even when no
    /// frame will come (mic mode B between takes).
    #[allow(dead_code)] // module API (vad)
    pub fn tap_closable(&self, capacity: usize) -> (Receiver<Arc<[f32]>>, TapCloser) {
        let (rx, id) = self.subscribe(capacity, false);
        (
            rx,
            TapCloser {
                shared: Arc::downgrade(&self.shared),
                id,
            },
        )
    }

    /// Like `tap`, but the first frame is what the take already holds, in
    /// mode A including the pre-roll (16 kHz, one larger frame), and the live
    /// frames follow without a gap or overlap. Called before the take starts
    /// (the `Recording` event comes first), the first frame is the ring: the
    /// part the take will start with. For a live transcript.
    #[allow(dead_code)] // module API (live_transcript)
    pub fn tap_take(&self, capacity: usize) -> Receiver<Arc<[f32]>> {
        self.subscribe(capacity, true).0
    }

    fn subscribe(&self, capacity: usize, backlog: bool) -> (Receiver<Arc<[f32]>>, u64) {
        let (tx, rx) = sync_channel(capacity.max(1));
        {
            let mut tap_tx = self.shared.tap_tx.lock().unwrap_or_else(|e| e.into_inner());
            if tap_tx.is_none() {
                let (ctx, crx) = sync_channel(TAP_QUEUE);
                let shared = self.shared.clone();
                match std::thread::Builder::new()
                    .name("audio-tap".into())
                    .spawn(move || tap_thread(shared, crx))
                {
                    Ok(_) => *tap_tx = Some(ctx),
                    Err(e) => log::error!("audio: cannot spawn the tap thread: {e}"),
                }
            }
        }
        // Under the recorder lock no chunk can slip between the backlog and
        // the first live chunk (`seq`).
        let r = self
            .shared
            .recorder
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let from = self.shared.seq.load(Ordering::Relaxed);
        let id = self.shared.next_tap.fetch_add(1, Ordering::Relaxed);
        if backlog {
            let held = r.snapshot();
            if !held.is_empty() {
                let rate = self.shared.rate.load(Ordering::Relaxed);
                let _ = tx.try_send(Arc::from(resample(&held, rate, TARGET_RATE)));
            }
        }
        self.shared
            .subscribers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((tx, from, id));
        self.shared.tapping.store(true, Ordering::Relaxed);
        drop(r);
        (rx, id)
    }
}

struct Worker {
    shared: Arc<Shared>,
    config: AudioConfig,
    stream: Option<cpal::Stream>,
    pending: Option<AudioConfig>,
    /// Test feed instead of a device (`Capture::spawn_fed`).
    fed: bool,
}

impl Worker {
    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Configure(c) => {
                if self.recording() {
                    self.pending = Some(c);
                } else if c != self.config {
                    self.config = c;
                    self.close();
                    self.apply_mode();
                }
            }
            Cmd::Start(reply) => {
                let _ = reply.send(self.start());
            }
            Cmd::Finish(grace, reply) => {
                if grace > 0 && (self.stream.is_some() || self.fed) {
                    std::thread::sleep(Duration::from_millis(grace as u64));
                }
                let samples = self.lock().finish();
                // A stream that failed during the take delivered a truncated take.
                if self.shared.broken.swap(false, Ordering::Relaxed) {
                    self.close();
                    self.after_take();
                    let _ = reply.send(Err(
                        "The microphone stopped during the recording. Check the device and try again."
                            .into(),
                    ));
                    return;
                }
                let rate = self.shared.rate.load(Ordering::Relaxed);
                self.after_take();
                let captured = Captured::from_device(&samples, rate);
                if !samples.is_empty() && captured.peak_rms == 0.0 {
                    log::warn!("audio: take holds only zeros (device delivers silence)");
                }
                let clipped = self.shared.clipped.load(Ordering::Relaxed);
                if clipped > 0 {
                    let db = self.shared.gain_db.load(Ordering::Relaxed);
                    log::warn!("audio: the boost of {db:+} dB clipped {clipped} of {} samples; lower the microphone boost", samples.len());
                }
                let _ = reply.send(Ok(captured));
            }
            Cmd::Cancel => {
                self.lock().finish();
                self.after_take();
            }
            Cmd::Meter(on) => {
                self.shared.metering.store(on, Ordering::Relaxed);
                if on && self.stream.is_none() {
                    if let Err(e) = self.open() {
                        log::warn!("audio: microphone test: {e}");
                    }
                } else if !on && self.config.mode == MicMode::PushToTalk && !self.recording() {
                    self.close();
                }
                if !on {
                    self.shared.level.store(0, Ordering::Relaxed);
                }
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Recorder> {
        self.shared
            .recorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn recording(&self) -> bool {
        self.lock().is_recording()
    }

    fn close(&mut self) {
        self.stream = None;
        self.shared.open.store(false, Ordering::Relaxed);
    }

    fn start(&mut self) -> Result<(), String> {
        if self.shared.broken.swap(false, Ordering::Relaxed) {
            log::warn!("audio: stream reported an error, reopening");
            self.close();
        }
        self.shared.level.store(0, Ordering::Relaxed);
        self.shared.clipped.store(0, Ordering::Relaxed);
        // The take starts before a mode B stream plays, so its first buffer counts.
        {
            let mut r = self.lock();
            r.start();
            r.reserve_take(self.shared.rate.load(Ordering::Relaxed) as usize * TAKE_RESERVE_S);
        }
        if self.stream.is_none() {
            if let Err(e) = self.open() {
                self.lock().finish();
                return Err(e);
            }
        }
        Ok(())
    }

    fn after_take(&mut self) {
        self.shared.level.store(0, Ordering::Relaxed);
        if let Some(c) = self.pending.take() {
            self.config = c;
            self.close();
            self.apply_mode();
        } else if self.config.mode == MicMode::PushToTalk
            && !self.shared.metering.load(Ordering::Relaxed)
        {
            self.close();
        }
    }

    fn apply_mode(&mut self) {
        if self.config.mode == MicMode::AlwaysOpen && self.stream.is_none() {
            if let Err(e) = self.open() {
                log::warn!("audio: cannot open microphone for pre-roll: {e}");
            }
        }
    }

    fn open(&mut self) -> Result<(), String> {
        if self.fed {
            let rate = self.shared.rate.load(Ordering::Relaxed);
            let cap = match self.config.mode {
                MicMode::AlwaysOpen => rate as usize * self.config.preroll_ms as usize / 1000,
                MicMode::PushToTalk => 0,
            };
            self.lock().set_ring_capacity(cap);
            *self.shared.device.lock().unwrap_or_else(|e| e.into_inner()) =
                Some("test feed".into());
            self.shared.open.store(true, Ordering::Relaxed);
            return Ok(());
        }
        let device = find_device(self.config.device.as_deref())?;
        let name = device.name().unwrap_or_default();
        let supported = device.default_input_config().map_err(|e| {
            let gone = matches!(e, cpal::DefaultStreamConfigError::DeviceNotAvailable);
            mic_error(&name, gone, e)
        })?;
        let rate = supported.sample_rate().0;
        let config: cpal::StreamConfig = supported.config();
        // Rate and ring are set before the first callback can run.
        self.shared.rate.store(rate, Ordering::Relaxed);
        let cap = match self.config.mode {
            MicMode::AlwaysOpen => rate as usize * self.config.preroll_ms as usize / 1000,
            MicMode::PushToTalk => 0,
        };
        {
            let mut r = self.lock();
            r.set_ring_capacity(cap);
            r.reserve_take(rate as usize * TAKE_RESERVE_S);
        }
        self.shared.peak.store(0, Ordering::Relaxed);
        self.shared.frames.store(0, Ordering::Relaxed);
        let shared = self.shared.clone();
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => build::<f32>(&device, &config, shared),
            cpal::SampleFormat::I16 => build::<i16>(&device, &config, shared),
            cpal::SampleFormat::U16 => build::<u16>(&device, &config, shared),
            cpal::SampleFormat::I32 => build::<i32>(&device, &config, shared),
            other => {
                log::warn!("audio: '{name}' delivers {other}");
                return Err(format!(
                    "The microphone '{name}' uses a sample format this app cannot read. Choose another microphone."
                ));
            }
        }
        .map_err(|e| {
            let gone = matches!(e, cpal::BuildStreamError::DeviceNotAvailable);
            mic_error(&name, gone, e)
        })?;
        stream.play().map_err(|e| {
            let gone = matches!(e, cpal::PlayStreamError::DeviceNotAvailable);
            mic_error(&name, gone, e)
        })?;
        log::info!(
            "audio: opened '{name}' {rate} Hz {} ch, mode {:?}",
            config.channels,
            self.config.mode
        );
        *self.shared.device.lock().unwrap_or_else(|e| e.into_inner()) = Some(name);
        self.shared.open.store(true, Ordering::Relaxed);
        self.stream = Some(stream);
        Ok(())
    }
}

/// The callback mixes to mono into a buffer reserved up front and takes the
/// recorder lock once per buffer (M5: 2 us median, 0 dropouts). The take
/// itself is reserved for 30 s at `start`, so it rarely grows in here.
fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = config.channels.max(1) as usize;
    let mut mono: Vec<f32> = Vec::with_capacity(8192);
    let err = shared.clone();
    device.build_input_stream(
        config,
        move |data: &[T], _| {
            mono.clear();
            mono.extend(data.chunks(channels).map(|frame| {
                frame
                    .iter()
                    .map(|s| <f32 as cpal::FromSample<T>>::from_sample_(*s))
                    .sum::<f32>()
                    / channels as f32
            }));
            shared.push(&mut mono);
        },
        move |e| {
            log::warn!("audio: stream error: {e}");
            err.broken.store(true, Ordering::Relaxed);
        },
        None,
    )
}

/// An English sentence for a microphone that could not be opened; the
/// driver's own text (localized, e.g. from WASAPI) only goes to the log.
fn mic_error(name: &str, gone: bool, raw: impl std::fmt::Display) -> String {
    log::warn!("audio: '{name}': {raw}");
    if gone {
        format!("The microphone '{name}' is not available. Connect it or choose another one.")
    } else {
        format!("The microphone '{name}' could not be opened. Check that no other program holds it exclusively and try again.")
    }
}

/// Device whose name contains `wanted` (case-insensitive), else the default.
fn find_device(wanted: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if let Some(w) = wanted {
        let w = w.to_lowercase();
        if let Ok(mut devices) = host.input_devices() {
            if let Some(d) = devices.find(|d| d.name().is_ok_and(|n| n.to_lowercase().contains(&w)))
            {
                return Ok(d);
            }
        }
        log::warn!("audio: no input device matches '{w}', using the default");
    }
    host.default_input_device()
        .ok_or_else(|| "No microphone found. Connect one and try again.".to_string())
}

pub fn input_device_names() -> Vec<String> {
    cpal::default_host()
        .input_devices()
        .map(|ds| ds.filter_map(|d| d.name().ok()).collect())
        .unwrap_or_default()
}

/// Name of the Windows default input device.
pub fn default_input_device_name() -> Option<String> {
    cpal::default_host()
        .default_input_device()
        .and_then(|d| d.name().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_errors_are_english_sentences() {
        let raw = "Das Gerät wird bereits verwendet. (0x8889000A)";
        let e = mic_error("RODE NT-USB", false, raw);
        assert!(e.starts_with("The microphone 'RODE NT-USB' could not be opened"));
        assert!(!e.contains("Gerät"));
        assert!(mic_error("X", true, raw).contains("is not available"));
    }

    fn sine(freq: f32, rate: u32, secs: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn ring_keeps_last_samples_only() {
        let mut r = Recorder::new(4);
        r.push(&[1.0, 2.0, 3.0]);
        r.push(&[4.0, 5.0, 6.0]);
        assert_eq!(r.ring_len(), 4);
        r.start();
        r.push(&[7.0]);
        assert_eq!(r.finish(), vec![3.0, 4.0, 5.0, 6.0, 7.0]);
    }

    #[test]
    fn chunk_larger_than_ring() {
        let mut r = Recorder::new(3);
        r.push(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        r.start();
        assert_eq!(r.finish(), vec![3.0, 4.0, 5.0]);
    }

    #[test]
    fn no_ring_means_no_preroll() {
        let mut r = Recorder::new(0);
        r.push(&[1.0, 2.0]);
        r.start();
        r.push(&[3.0]);
        assert_eq!(r.finish(), vec![3.0]);
        assert!(!r.is_recording());
    }

    #[test]
    fn ring_refills_after_take_and_shrinks() {
        let mut r = Recorder::new(5);
        r.start();
        r.push(&[1.0; 10]);
        assert_eq!(r.finish().len(), 10);
        assert_eq!(r.ring_len(), 0);
        r.push(&[2.0; 5]);
        r.set_ring_capacity(2);
        assert_eq!(r.ring_len(), 2);
    }

    #[test]
    fn resample_lengths() {
        assert_eq!(resample(&vec![0.0; 48_000], 48_000, 16_000).len(), 16_000);
        assert_eq!(resample(&vec![0.0; 44_100], 44_100, 16_000).len(), 16_000);
        assert_eq!(resample(&vec![0.0; 8_000], 8_000, 16_000).len(), 16_000);
        assert_eq!(resample(&[0.5; 10], 16_000, 16_000), vec![0.5; 10]);
    }

    #[test]
    fn resample_keeps_dc_and_passband() {
        let dc = resample(&vec![0.25; 4800], 48_000, 16_000);
        assert!(dc[100..1500].iter().all(|v| (v - 0.25).abs() < 1e-3));
        for rate in [48_000, 44_100] {
            let out = resample(&sine(1000.0, rate, 1.0), rate, TARGET_RATE);
            let r = rms(&out[200..15_800]);
            assert!(
                (r - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01,
                "rate {rate}: rms {r}"
            );
        }
    }

    #[test]
    fn resample_removes_alias_band() {
        // 12 kHz is above the 8 kHz Nyquist of 16 kHz: must not fold back.
        for rate in [48_000, 44_100] {
            let out = resample(&sine(12_000.0, rate, 1.0), rate, TARGET_RATE);
            let r = rms(&out[200..15_800]);
            assert!(r < 0.01, "rate {rate}: alias rms {r}");
        }
    }

    #[test]
    fn stream_resampler_matches_batch() {
        for rate in [48_000, 44_100, 16_000] {
            let input = sine(440.0, rate, 0.5);
            let batch = resample(&input, rate, TARGET_RATE);
            let mut r = StreamResampler::new(rate, TARGET_RATE);
            let mut out = Vec::new();
            for chunk in input.chunks(441) {
                r.push(chunk, &mut out);
            }
            assert!(
                out.len() <= batch.len() && out.len() + 64 > batch.len(),
                "rate {rate}"
            );
            let worst = out
                .iter()
                .zip(&batch)
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            assert!(worst < 1e-5, "rate {rate}: {worst}");
            // The buffer stays small: only the filter's history is kept.
            assert!(r.buf.len() < 1000);
        }
    }

    fn worker(mode: MicMode) -> Worker {
        let cap = Capture::spawn(AudioConfig {
            mode: MicMode::PushToTalk,
            device: None,
            preroll_ms: 0,
        });
        Worker {
            shared: cap.shared.clone(),
            config: AudioConfig {
                mode,
                device: None,
                preroll_ms: 0,
            },
            stream: None,
            pending: None,
            fed: false,
        }
    }

    #[test]
    fn broken_stream_fails_the_take() {
        let mut w = worker(MicMode::AlwaysOpen);
        w.lock().start();
        w.shared.push(&mut [0.5; 480]);
        w.shared.broken.store(true, Ordering::Relaxed);
        let (tx, rx) = channel();
        w.handle(Cmd::Finish(0, tx));
        let r = rx.recv().unwrap();
        assert!(r.unwrap_err().contains("microphone stopped"));
        assert!(!w.recording());
        // The flag is consumed: the next take starts clean.
        assert!(!w.shared.broken.load(Ordering::Relaxed));
    }

    #[test]
    fn tap_delivers_16k_frames_and_drops_when_full() {
        let cap = Capture::spawn(AudioConfig {
            mode: MicMode::PushToTalk,
            device: None,
            preroll_ms: 0,
        });
        // No subscriber: the callback path does no tap work.
        assert!(!cap.shared.tapping.load(Ordering::Relaxed));
        cap.shared.rate.store(48_000, Ordering::Relaxed);
        let rx = cap.tap(2);
        assert!(cap.shared.tapping.load(Ordering::Relaxed));
        for _ in 0..20 {
            cap.shared.push(&mut [0.25; 480]);
        }
        std::thread::sleep(Duration::from_millis(200));
        let frames: Vec<_> = rx.try_iter().collect();
        assert_eq!(frames.len(), 2, "bounded to the capacity, rest dropped");
        assert!(frames.iter().all(|f| (100..=200).contains(&f.len())));
        drop(rx);
        cap.shared.push(&mut [0.25; 480]);
        std::thread::sleep(Duration::from_millis(200));
        cap.shared.push(&mut [0.25; 480]);
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !cap.shared.tapping.load(Ordering::Relaxed),
            "last subscriber gone"
        );
    }

    #[test]
    fn mic_info_reports_silence() {
        let cap = Capture::spawn(AudioConfig {
            mode: MicMode::PushToTalk,
            device: None,
            preroll_ms: 0,
        });
        cap.shared.rate.store(48_000, Ordering::Relaxed);
        cap.shared.open.store(true, Ordering::Relaxed);
        for _ in 0..30 {
            cap.shared.push(&mut [0.0; 960]);
        }
        assert!(cap.mic_info().silent);
        cap.shared.push(&mut [0.1; 960]);
        assert!(!cap.mic_info().silent);
    }

    #[test]
    fn voiced_time_separates_voice_from_rustle() {
        // Broadband noise (rustling, breath): loud, but crosses zero often.
        let mut x = 12345u32;
        let rustle: Vec<f32> = (0..16_000 * 3)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x as f32 / u32::MAX as f32 - 0.5) * 0.3
            })
            .collect();
        assert!(voiced_ms(&rustle) < 100, "{}", voiced_ms(&rustle));
        // A vowel: 140 Hz pitch with three harmonics.
        let vowel: Vec<f32> = (0..16_000)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                (1..=3)
                    .map(|h| (2.0 * std::f32::consts::PI * 140.0 * h as f32 * t).sin() / h as f32)
                    .sum::<f32>()
                    * 0.1
            })
            .collect();
        assert!(voiced_ms(&vowel) >= 960, "{}", voiced_ms(&vowel));
        assert_eq!(voiced_ms(&vec![0.0; 16_000]), 0);
        // Real speech, when the sample is on this machine.
        let jfk = std::env::var("TFL_JFK")
            .unwrap_or_else(|_| r"D:\GIT\whisper.cpp\samples\jfk.wav".into());
        if let Ok(mut r) = hound::WavReader::open(&jfk) {
            let s: Vec<f32> = r
                .samples::<i16>()
                .filter_map(Result::ok)
                .map(|v| v as f32 / 32768.0)
                .collect();
            let v = voiced_ms(&s);
            assert!(v > 3000, "jfk voiced {v} ms");
        }
    }

    #[test]
    fn tap_take_starts_with_the_ring_and_has_no_gap() {
        let cap = Capture::spawn(AudioConfig {
            mode: MicMode::PushToTalk,
            device: None,
            preroll_ms: 0,
        });
        cap.shared.rate.store(16_000, Ordering::Relaxed);
        // Ring of 0.5 s holding a ramp 0..800.
        cap.shared.recorder.lock().unwrap().set_ring_capacity(8_000);
        let ramp: Vec<f32> = (0..800).map(|i| i as f32 / 10_000.0).collect();
        cap.shared.push(&mut ramp.clone());
        let plain = cap.tap(100);
        let rx = cap.tap_take(100);
        let next: Vec<f32> = (800..960).map(|i| i as f32 / 10_000.0).collect();
        cap.shared.push(&mut next.clone());
        std::thread::sleep(Duration::from_millis(200));
        let frames: Vec<Arc<[f32]>> = rx.try_iter().collect();
        assert_eq!(frames[0].len(), 800, "backlog = ring");
        assert!((frames[0][799] - 0.0799).abs() < 1e-6);
        let live: usize = frames[1..].iter().map(|f| f.len()).sum();
        assert!(live > 100 && live <= 160, "only the new chunk: {live}");
        // The plain tap never sees the backlog.
        assert!(plain.try_iter().all(|f| f.len() <= 160));
        // Started take: the backlog is the take (ring 960 + 160 after the start).
        cap.shared.recorder.lock().unwrap().start();
        cap.shared.push(&mut next.clone());
        let rx2 = cap.tap_take(10);
        assert_eq!(rx2.recv().unwrap().len(), 1120);
    }

    #[test]
    fn closing_a_tap_wakes_a_blocked_receiver() {
        let cap = Capture::spawn(AudioConfig {
            mode: MicMode::PushToTalk,
            device: None,
            preroll_ms: 0,
        });
        let (rx, closer) = cap.tap_closable(4);
        let waiter = std::thread::spawn(move || rx.recv().is_err());
        std::thread::sleep(Duration::from_millis(100));
        let t = std::time::Instant::now();
        closer.close();
        assert!(waiter.join().unwrap(), "recv ended with disconnected");
        assert!(t.elapsed() < Duration::from_millis(500));
        // Dropping the closer closes too.
        let (rx, closer) = cap.tap_closable(4);
        drop(closer);
        assert!(rx.recv().is_err());
    }

    #[test]
    fn microphone_test_gives_a_level_without_a_take() {
        let (cap, _fed) = Capture::spawn_fed(
            AudioConfig {
                mode: MicMode::PushToTalk,
                device: None,
                preroll_ms: 0,
            },
            vec![0.3; 48_000],
            48_000,
        );
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(cap.level(), 0.0, "mode B, no take: stream closed, no level");
        cap.meter(true);
        std::thread::sleep(Duration::from_millis(150));
        assert!(cap.metering());
        assert!(cap.level() > 0.2, "{}", cap.level());
        assert!(cap.mic_info().open);
        cap.meter(false);
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !cap.mic_info().open,
            "mode B: the test closed the stream again"
        );
        assert_eq!(cap.level(), 0.0);
    }

    #[test]
    fn fed_capture_delivers_frames_like_a_device() {
        let (cap, fed) = Capture::spawn_fed(
            AudioConfig {
                mode: MicMode::AlwaysOpen,
                device: None,
                preroll_ms: 200,
            },
            vec![0.2; 48_000 / 2],
            48_000,
        );
        let rx = cap.tap(100);
        std::thread::sleep(Duration::from_millis(300));
        cap.start().unwrap();
        fed.recv().unwrap();
        let take = cap.finish(0).unwrap();
        // Pre-roll (200 ms) plus what came after the start, all at 16 kHz.
        assert!(
            take.duration_ms() >= 350 && take.duration_ms() <= 520,
            "{}",
            take.duration_ms()
        );
        assert!(rx.try_iter().count() > 20);
        assert_eq!(cap.mic_info().device.as_deref(), Some("test feed"));
    }

    #[test]
    fn peak_window_ignores_silent_preroll() {
        let mut s = vec![0.0; 24_000];
        s.extend(vec![0.5; 480]);
        assert!((peak_window_rms(&s, 480) - 0.5).abs() < 1e-6);
        assert!(rms(&s) < 0.1);
    }

    #[test]
    fn gain_is_exact_doubles_and_clips() {
        let input = sine(440.0, 16_000, 0.1);
        let mut same = input.clone();
        assert_eq!(apply_gain(&mut same, 0), 0);
        assert!(same
            .iter()
            .zip(&input)
            .all(|(a, b)| a.to_bits() == b.to_bits()));
        let mut quiet: Vec<f32> = input.iter().map(|v| v * 0.2).collect();
        assert_eq!(apply_gain(&mut quiet, 6), 0);
        let ratio = rms(&quiet) / rms(&input) / 0.2;
        assert!((ratio - 2.0).abs() < 0.01, "+6 dB: {ratio}");
        // +12 dB on a full-scale sine: the tops clip, counted, never above 1.
        let mut loud = input.clone();
        let clipped = apply_gain(&mut loud, 12);
        assert!(clipped > 0 && clipped < loud.len() as u64, "{clipped}");
        assert!(loud.iter().all(|v| v.abs() <= 1.0));
    }

    #[test]
    fn gain_reaches_level_take_and_tap() {
        let (cap, fed) = Capture::spawn_fed(
            AudioConfig {
                mode: MicMode::PushToTalk,
                device: None,
                preroll_ms: 0,
            },
            vec![0.1; 16_000 / 2],
            16_000,
        );
        cap.set_gain_db(6);
        cap.start().unwrap();
        let rx = cap.tap(100);
        std::thread::sleep(Duration::from_millis(100));
        assert!((cap.level() - 0.2).abs() < 0.01, "{}", cap.level());
        fed.recv().unwrap();
        let take = cap.finish(0).unwrap();
        assert!((take.samples[100] - 0.2).abs() < 0.01);
        assert!(rx
            .try_iter()
            .all(|f| f.iter().all(|v| (v - 0.2).abs() < 0.01)));
    }
}
