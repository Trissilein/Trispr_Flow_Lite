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
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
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

/// Band-limited resampling with a windowed-sinc FIR (Blackman, 8 zero
/// crossings per side), rational ratio, one precomputed filter per phase.
/// 48 kHz -> 16 kHz is plain 3:1 decimation; 44.1 kHz uses 160 phases.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    let g = gcd(from, to);
    let (l, m) = ((to / g) as usize, (from / g) as usize);
    // Cutoff at 90 % of the lower Nyquist, in cycles per input sample.
    let fc = 0.45 * from.min(to) as f64 / from as f64;
    let hw = (8.0 / (2.0 * fc)).ceil() as usize; // half width in input samples
    let taps = 2 * hw;
    let mut bank = vec![0f32; l * taps];
    for p in 0..l {
        let frac = p as f64 / l as f64;
        let row = &mut bank[p * taps..(p + 1) * taps];
        let mut sum = 0.0;
        for (k, w) in row.iter_mut().enumerate() {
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
            let v = sinc * win;
            *w = v as f32;
            sum += v;
        }
        for w in row.iter_mut() {
            *w /= sum as f32;
        }
    }
    let out_len = (input.len() * l).div_ceil(m);
    let n = input.len() as isize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i * m;
        let base = (pos / l) as isize;
        let row = &bank[(pos % l) * taps..(pos % l + 1) * taps];
        let start = base - hw as isize + 1;
        let mut acc = 0f32;
        if start >= 0 && start + taps as isize <= n {
            let s = &input[start as usize..start as usize + taps];
            for (a, b) in s.iter().zip(row) {
                acc += a * b;
            }
        } else {
            for (k, w) in row.iter().enumerate() {
                let j = start + k as isize;
                if (0..n).contains(&j) {
                    acc += input[j as usize] * w;
                }
            }
        }
        out.push(acc);
    }
    out
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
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
}

impl Captured {
    pub fn from_device(samples: &[f32], rate: u32) -> Self {
        let samples = resample(samples, rate, TARGET_RATE);
        let peak_rms = peak_window_rms(&samples, (TARGET_RATE as usize * 30) / 1000);
        Self { samples, peak_rms }
    }

    pub fn duration_ms(&self) -> u64 {
        self.samples.len() as u64 * 1000 / TARGET_RATE as u64
    }
}

struct Shared {
    recorder: Mutex<Recorder>,
    rate: AtomicU32,
    level: AtomicU32,
    broken: AtomicBool,
}

impl Shared {
    fn push(&self, mono: &[f32]) {
        let mut r = self.recorder.lock().unwrap_or_else(|e| e.into_inner());
        r.push(mono);
        if r.is_recording() {
            self.level.store(rms(mono).to_bits(), Ordering::Relaxed);
        }
    }
}

enum Cmd {
    Configure(AudioConfig),
    Start(Sender<Result<(), String>>),
    Finish(u32, Sender<Result<Captured, String>>),
    Cancel,
}

pub struct Capture {
    tx: Mutex<Sender<Cmd>>,
    shared: Arc<Shared>,
}

impl Capture {
    pub fn spawn(config: AudioConfig) -> Arc<Self> {
        let shared = Arc::new(Shared {
            recorder: Mutex::new(Recorder::new(0)),
            rate: AtomicU32::new(0),
            level: AtomicU32::new(0),
            broken: AtomicBool::new(false),
        });
        let (tx, rx) = channel::<Cmd>();
        let s = shared.clone();
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                let mut worker = Worker {
                    shared: s,
                    config,
                    stream: None,
                    pending: None,
                };
                worker.apply_mode();
                while let Ok(cmd) = rx.recv() {
                    worker.handle(cmd);
                }
            })
            .expect("spawn audio thread");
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

    /// Level of the last callback while recording, 0..1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Ordering::Relaxed))
    }
}

struct Worker {
    shared: Arc<Shared>,
    config: AudioConfig,
    stream: Option<cpal::Stream>,
    pending: Option<AudioConfig>,
}

impl Worker {
    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Configure(c) => {
                if self.recording() {
                    self.pending = Some(c);
                } else if c != self.config {
                    self.config = c;
                    self.stream = None;
                    self.apply_mode();
                }
            }
            Cmd::Start(reply) => {
                let _ = reply.send(self.start());
            }
            Cmd::Finish(grace, reply) => {
                if grace > 0 && self.stream.is_some() {
                    std::thread::sleep(Duration::from_millis(grace as u64));
                }
                let samples = self.lock().finish();
                let rate = self.shared.rate.load(Ordering::Relaxed);
                self.after_take();
                let captured = Captured::from_device(&samples, rate);
                if !samples.is_empty() && captured.peak_rms == 0.0 {
                    log::warn!("audio: take holds only zeros (device delivers silence)");
                }
                let _ = reply.send(Ok(captured));
            }
            Cmd::Cancel => {
                self.lock().finish();
                self.after_take();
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

    fn start(&mut self) -> Result<(), String> {
        if self.shared.broken.swap(false, Ordering::Relaxed) {
            log::warn!("audio: stream reported an error, reopening");
            self.stream = None;
        }
        if self.stream.is_none() {
            self.open()?;
        }
        self.shared.level.store(0, Ordering::Relaxed);
        self.lock().start();
        Ok(())
    }

    fn after_take(&mut self) {
        self.shared.level.store(0, Ordering::Relaxed);
        if let Some(c) = self.pending.take() {
            self.config = c;
            self.stream = None;
            self.apply_mode();
        } else if self.config.mode == MicMode::PushToTalk {
            self.stream = None;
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
        let device = find_device(self.config.device.as_deref())?;
        let name = device.name().unwrap_or_default();
        let supported = device
            .default_input_config()
            .map_err(|e| format!("microphone '{name}': {e}"))?;
        let rate = supported.sample_rate().0;
        let config: cpal::StreamConfig = supported.config();
        let shared = self.shared.clone();
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => build::<f32>(&device, &config, shared),
            cpal::SampleFormat::I16 => build::<i16>(&device, &config, shared),
            cpal::SampleFormat::U16 => build::<u16>(&device, &config, shared),
            cpal::SampleFormat::I32 => build::<i32>(&device, &config, shared),
            other => return Err(format!("microphone '{name}': unsupported format {other}")),
        }
        .map_err(|e| format!("microphone '{name}': {e}"))?;
        stream
            .play()
            .map_err(|e| format!("microphone '{name}': {e}"))?;
        self.shared.rate.store(rate, Ordering::Relaxed);
        let cap = match self.config.mode {
            MicMode::AlwaysOpen => rate as usize * self.config.preroll_ms as usize / 1000,
            MicMode::PushToTalk => 0,
        };
        self.lock().set_ring_capacity(cap);
        log::info!(
            "audio: opened '{name}' {rate} Hz {} ch, mode {:?}",
            config.channels,
            self.config.mode
        );
        self.stream = Some(stream);
        Ok(())
    }
}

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
    let mut mono: Vec<f32> = Vec::with_capacity(4096);
    let err = shared.clone();
    device.build_input_stream(
        config,
        move |data: &[T], _| {
            mono.clear();
            for frame in data.chunks(channels) {
                let sum: f32 = frame
                    .iter()
                    .map(|s| <f32 as cpal::FromSample<T>>::from_sample_(*s))
                    .sum();
                mono.push(sum / channels as f32);
            }
            shared.push(&mono);
        },
        move |e| {
            log::warn!("audio: stream error: {e}");
            err.broken.store(true, Ordering::Relaxed);
        },
        None,
    )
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn peak_window_ignores_silent_preroll() {
        let mut s = vec![0.0; 24_000];
        s.extend(vec![0.5; 480]);
        assert!((peak_window_rms(&s, 480) - 0.5).abs() < 1e-6);
        assert!(rms(&s) < 0.1);
    }
}
