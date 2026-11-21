//! Measurements of the detector on synthetic and recorded signals, through the
//! same chain as the app: frames -> `Controller` -> start/stop -> the core's
//! `Recorder` (ring-buffer pre-roll and take) -> take. What the sim replaces
//! is only the audio device and the pipeline thread (see `Sim`); the missing
//! piece for a real end-to-end run is a way to feed WAV frames into
//! `Capture`, which the core does not have.
//!
//! `cargo test vad::scenarios -- --nocapture` prints the tables used in the
//! report. `jfk.wav` comes from `TFL_JFK` or `D:\GIT\whisper.cpp\samples\jfk.wav`.

use super::control::{Act, Controller, Env};
use super::detect::Tuning;
use crate::core::audio::{resample, rms, Recorder};
use crate::core::pipeline::PipelineState;

const F: usize = 160;
const MS: usize = 16;

// ------------------------------------------------------------------ signals

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

/// White noise with the given RMS (in dBFS).
fn white(n: usize, dbfs: f32, seed: u64) -> Vec<f32> {
    let mut r = Rng(seed | 1);
    let a = db(dbfs) * 3f32.sqrt();
    (0..n).map(|_| r.next() * a).collect()
}

/// Mains hum: 50 Hz and three harmonics, RMS in dBFS.
fn hum(n: usize, dbfs: f32) -> Vec<f32> {
    let a = db(dbfs) * 2f32.sqrt() / 2.0;
    (0..n)
        .map(|i| {
            let t = i as f32 / 16_000.0;
            (1..=4)
                .map(|h| a / h as f32 * (2.0 * std::f32::consts::PI * 50.0 * h as f32 * t).sin())
                .sum()
        })
        .collect()
}

fn add(a: &mut [f32], b: &[f32]) {
    for (x, y) in a.iter_mut().zip(b) {
        *x += y;
    }
}

fn silence(ms: usize) -> Vec<f32> {
    vec![0.0; ms * MS]
}

/// Key clicks: broadband bursts of about 3 ms (time constant 1.5 ms), about
/// 7 per second with jitter, amplitude `amp`.
fn clicks(n: usize, amp: f32, seed: u64) -> Vec<f32> {
    let mut r = Rng(seed | 1);
    let mut out = vec![0.0; n];
    let mut at = 2000usize;
    while at + 400 < n {
        for k in 0..400 {
            out[at + k] += amp * r.next() * (-(k as f32) / 25.0).exp();
        }
        at += 1600 + ((r.next().abs() * 1800.0) as usize);
    }
    out
}

/// Desk knocks: 300 Hz thump with a 30 ms decay, about 2 per second.
fn knocks(n: usize, amp: f32) -> Vec<f32> {
    let mut out = vec![0.0; n];
    let mut at = 3000usize;
    while at + 1600 < n {
        for k in 0..1600 {
            let t = k as f32 / 16_000.0;
            out[at + k] +=
                amp * (2.0 * std::f32::consts::PI * 300.0 * t).sin() * (-(k as f32) / 480.0).exp();
        }
        at += 8000;
    }
    out
}

fn jfk() -> Option<Vec<f32>> {
    let path = std::env::var("TFL_JFK")
        .unwrap_or_else(|_| r"D:\GIT\whisper.cpp\samples\jfk.wav".to_string());
    if !std::path::Path::new(&path).exists() {
        eprintln!("skipped: {path} not found");
        return None;
    }
    let (mono, rate, _) = crate::selftest::read_wav(&path).expect("read jfk.wav");
    Some(resample(&mono, rate, 16_000))
}

/// First and last sample of the speech in the clean clip: at least three
/// frames in a row louder than -50 dBFS (RMS). Independent of the detector
/// (which looks at a band and at a floor).
fn speech_span(clean: &[f32]) -> (usize, usize) {
    let thr = db(-50.0);
    let loud: Vec<bool> = clean
        .as_chunks::<F>()
        .0
        .iter()
        .map(|f| rms(f) > thr)
        .collect();
    let first = (0..loud.len().saturating_sub(2))
        .find(|&i| loud[i..i + 3].iter().all(|&b| b))
        .unwrap();
    let last = (2..loud.len())
        .rev()
        .find(|&i| loud[i - 2..=i].iter().all(|&b| b))
        .unwrap();
    (first * F, (last + 1) * F)
}

// ---------------------------------------------------------------------- sim

#[derive(Debug, Clone)]
struct Take {
    /// When `start_take` was called (ms into the signal).
    detected_ms: f32,
    /// Start to stop: what the pipeline reports as the key-hold time.
    held_ms: f32,
    /// First and one-past-last sample of the take in the signal, in ms.
    start_ms: f32,
    end_ms: f32,
    samples: Vec<f32>,
}

#[derive(Default, Debug)]
struct Run {
    takes: Vec<Take>,
    cancels: usize,
}

struct Params {
    preroll_ms: u32,
    grace_ms: u32,
    sens: u8,
    /// Transcription plus paste, as seen by the pipeline.
    busy_ms: u32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            preroll_ms: 1500,
            grace_ms: 300,
            sens: 3,
            busy_ms: 1000,
        }
    }
}

/// The pipeline and the capture as far as the detector sees them:
/// idle -> recording -> transcribing (grace time still recording) -> pasting
/// -> idle with a lockout; the real `Recorder` for ring and take.
fn simulate(sig: &[f32], p: &Params) -> Run {
    let mut ring = Recorder::new(p.preroll_ms as usize * MS);
    let mut ctl = Controller::new(Tuning::new(p.sens, p.grace_ms));
    let mut run = Run::default();
    let mut state = PipelineState::Idle;
    let (mut grace_left, mut busy_left, mut lock_left) = (None::<u32>, 0u32, 0u32);
    let (mut start_abs, mut detected, mut held) = (0usize, 0f32, 0f32);
    for (i, frame) in sig.as_chunks::<F>().0.iter().enumerate() {
        ring.push(frame);
        if let Some(g) = grace_left {
            if g == 0 {
                let samples = ring.finish();
                run.takes.push(Take {
                    detected_ms: detected,
                    held_ms: held,
                    start_ms: start_abs as f32 / MS as f32,
                    end_ms: (start_abs + samples.len()) as f32 / MS as f32,
                    samples,
                });
                grace_left = None;
                busy_left = p.busy_ms / 10;
            } else {
                grace_left = Some(g - 1);
            }
        } else if busy_left > 0 {
            busy_left -= 1;
            if busy_left == 0 {
                state = PipelineState::Idle;
                lock_left = 60;
            }
        } else {
            lock_left = lock_left.saturating_sub(1);
        }
        let env = Env {
            state,
            lockout: lock_left > 0,
        };
        for (_, act) in ctl.feed(frame, env) {
            match act {
                Act::Start if state == PipelineState::Idle => {
                    let pre = ring.ring_len();
                    ring.start();
                    start_abs = (i + 1) * F - pre;
                    detected = (i + 1) as f32 * 10.0;
                    state = PipelineState::Recording;
                }
                Act::Stop if state == PipelineState::Recording => {
                    held = (i + 1) as f32 * 10.0 - detected;
                    state = PipelineState::Transcribing;
                    grace_left = Some(p.grace_ms / 10);
                }
                Act::Cancel if state == PipelineState::Recording => {
                    ring.finish();
                    state = PipelineState::Idle;
                    run.cancels += 1;
                }
                _ => {}
            }
        }
    }
    // A signal that ends inside a take: finish it like the pipeline would.
    if ring.is_recording() {
        let samples = ring.finish();
        run.takes.push(Take {
            detected_ms: detected,
            held_ms: (sig.len() as f32 / MS as f32) - detected,
            start_ms: start_abs as f32 / MS as f32,
            end_ms: (start_abs + samples.len()) as f32 / MS as f32,
            samples,
        });
    }
    run
}

/// Lead silence, the clip, tail silence, all over the same background.
fn scene(clip: &[f32], lead_ms: usize, tail_ms: usize, bg: impl Fn(usize) -> Vec<f32>) -> Vec<f32> {
    let mut s = silence(lead_ms);
    s.extend_from_slice(clip);
    s.extend(silence(tail_ms));
    let b = bg(s.len());
    add(&mut s, &b);
    s
}

const ROOM: f32 = -68.0;

fn room(n: usize) -> Vec<f32> {
    white(n, ROOM, 7)
}

struct Metrics {
    takes: usize,
    cancels: usize,
    /// From the first sound to `start_take` (first take that touches the speech).
    delay_ms: f32,
    /// Speech before the first take / after the last take.
    cut_start_ms: f32,
    cut_end_ms: f32,
    /// Speech that is in no take (includes the two cuts and gaps between takes).
    lost_ms: f32,
    /// Audio before the speech / after it inside the take.
    lead_ms: f32,
    tail_ms: f32,
}

/// Metrics for the speech `span` (clean-file positions shifted by `offset`
/// samples), over the takes that touch it.
fn measure(run: &Run, span: (usize, usize), offset: usize) -> Metrics {
    let (on, off) = (
        (span.0 + offset) as f32 / MS as f32,
        (span.1 + offset) as f32 / MS as f32,
    );
    let hit: Vec<&Take> = run
        .takes
        .iter()
        .filter(|t| t.end_ms > on && t.start_ms < off)
        .collect();
    let covered = |ms: f32| hit.iter().any(|t| t.start_ms <= ms && ms < t.end_ms);
    let lost = (0..((off - on) as usize / 10))
        .filter(|k| !covered(on + *k as f32 * 10.0 + 5.0))
        .count() as f32
        * 10.0;
    let (Some(first), Some(last)) = (hit.first(), hit.last()) else {
        return Metrics {
            takes: run.takes.len(),
            cancels: run.cancels,
            delay_ms: f32::NAN,
            cut_start_ms: off - on,
            cut_end_ms: off - on,
            lost_ms: off - on,
            lead_ms: 0.0,
            tail_ms: 0.0,
        };
    };
    Metrics {
        takes: run.takes.len(),
        cancels: run.cancels,
        delay_ms: first.detected_ms - on,
        cut_start_ms: (first.start_ms - on).max(0.0),
        cut_end_ms: (off - last.end_ms).max(0.0),
        lost_ms: lost,
        lead_ms: (on - first.start_ms).max(0.0),
        tail_ms: (last.end_ms - off).max(0.0),
    }
}

fn row(name: &str, m: &Metrics) {
    println!(
        "{name:<30} takes {} cancel {} | delay {:>4.0} ms | cut start {:>4.0} end {:>4.0} | lost {:>5.0} ms | lead {:>5.0} tail {:>5.0} ms",
        m.takes, m.cancels, m.delay_ms, m.cut_start_ms, m.cut_end_ms, m.lost_ms, m.lead_ms, m.tail_ms
    );
}

// ------------------------------------------------------------------- tests

#[test]
fn clean_clip_one_take_nothing_cut() {
    let Some(clip) = jfk() else { return };
    let span = speech_span(&clip);
    println!(
        "jfk.wav: {:.2} s, speech {:.2} to {:.2} s",
        clip.len() as f32 / 16_000.0,
        span.0 as f32 / 16_000.0,
        span.1 as f32 / 16_000.0
    );
    for (lead, tail) in [(2000, 3000), (500, 2000)] {
        let sig = scene(&clip, lead, tail, room);
        let run = simulate(&sig, &Params::default());
        let m = measure(&run, span, lead * MS);
        row(&format!("jfk room, lead {lead} ms"), &m);
        assert_eq!(m.takes, 1);
        assert_eq!(m.cut_start_ms, 0.0, "first word cut");
        assert_eq!(m.cut_end_ms, 0.0, "last word cut");
        assert!(m.delay_ms < 450.0, "{}", m.delay_ms);
        assert!(m.tail_ms <= 1100.0, "tail {}", m.tail_ms);
    }
    // Digital silence around the clip.
    let sig = scene(&clip, 2000, 3000, |n| vec![0.0; n]);
    let m = measure(&simulate(&sig, &Params::default()), span, 2000 * MS);
    row("jfk digital silence", &m);
    assert_eq!((m.takes, m.lost_ms), (1, 0.0));
}

#[test]
fn sensitivity_and_noise_sweep() {
    let Some(clip) = jfk() else { return };
    let span = speech_span(&clip);
    println!("-- sensitivity x white noise (RMS dBFS) under jfk.wav, lead 2000 ms");
    let mut table = Vec::new();
    for noise in [-60.0f32, -50.0, -40.0, -35.0, -30.0] {
        for sens in 1..=5u8 {
            let sig = scene(&clip, 2000, 3000, |n| {
                let mut b = room(n);
                add(&mut b, &white(n, noise, 11));
                b
            });
            let run = simulate(
                &sig,
                &Params {
                    sens,
                    ..Params::default()
                },
            );
            let m = measure(&run, span, 2000 * MS);
            row(&format!("noise {noise:>4} dBFS sens {sens}"), &m);
            table.push((noise, sens, m));
        }
    }
    for (noise, sens, m) in &table {
        if m.takes > 0 {
            assert!(
                m.delay_ms + 100.0 < super::NEEDED_PREROLL_MS as f32,
                "noise {noise} sens {sens}: {}",
                m.delay_ms
            );
        }
    }
    // Working range: up to -50 dBFS noise (a busy open office is about -45) the
    // speech comes in one take with nothing lost. Louder noise splits the take
    // at pauses and loses soft syllables: the table shows where.
    for (noise, sens, m) in &table {
        if *noise <= -50.0 {
            assert_eq!(m.takes, 1, "noise {noise} sens {sens}");
            assert_eq!(m.lost_ms, 0.0, "noise {noise} sens {sens}");
        }
        // Whatever the noise: a take that starts is never short of pre-roll.
        if m.takes > 0 {
            assert_eq!(m.cut_start_ms, 0.0, "noise {noise} sens {sens}");
        }
    }
}

#[test]
fn hum_does_not_hide_speech_or_trigger() {
    let Some(clip) = jfk() else { return };
    let span = speech_span(&clip);
    let sig = scene(&clip, 2000, 3000, |n| {
        let mut b = room(n);
        add(&mut b, &hum(n, -35.0));
        b
    });
    let m = measure(&simulate(&sig, &Params::default()), span, 2000 * MS);
    row("jfk + 50 Hz hum -35 dBFS", &m);
    assert_eq!((m.takes, m.lost_ms), (1, 0.0));
    let only_hum = {
        let mut b = room(16_000 * 30);
        add(&mut b, &hum(16_000 * 30, -30.0));
        b
    };
    assert!(simulate(&only_hum, &Params::default()).takes.is_empty());
}

#[test]
fn clicks_and_knocks_never_start_a_take() {
    let n = 16_000 * 40;
    println!(
        "-- 40 s of key clicks (amplitude 0.5) / desk knocks (0.3), false starts per sensitivity"
    );
    for sens in 1..=5u8 {
        let mut c = room(n);
        add(&mut c, &clicks(n, 0.5, 3));
        let mut k = room(n);
        add(&mut k, &knocks(n, 0.3));
        let p = Params {
            sens,
            ..Params::default()
        };
        let (rc, rk) = (simulate(&c, &p), simulate(&k, &p));
        println!(
            "sens {sens}: clicks {} false starts, knocks {} false starts",
            rc.takes.len(),
            rk.takes.len()
        );
        if sens <= 3 {
            assert!(rc.takes.is_empty(), "clicks at sens {sens}");
            assert!(rk.takes.is_empty(), "knocks at sens {sens}");
        }
    }
}

#[test]
fn steady_noise_never_starts_and_a_noise_step_is_cancelled() {
    let n = 16_000 * 30;
    println!("-- steady noise for 30 s from the first sample");
    for level in [-50.0f32, -40.0, -30.0, -20.0] {
        let sig = white(n, level, 5);
        for sens in [1u8, 3, 5] {
            let r = simulate(
                &sig,
                &Params {
                    sens,
                    ..Params::default()
                },
            );
            println!("white {level} dBFS sens {sens}: {} takes", r.takes.len());
            assert!(r.takes.is_empty(), "{level} {sens}");
        }
    }
    // A fan starts after 3 s of quiet: at most one false take, and it is cancelled.
    let mut sig = room(n);
    let step = white(n - 16_000 * 3, -35.0, 9);
    add(&mut sig[16_000 * 3..], &step);
    let r = simulate(&sig, &Params::default());
    println!(
        "noise step -35 dBFS after 3 s: {} takes kept, {} cancelled",
        r.takes.len(),
        r.cancels
    );
    assert!(r.takes.len() + r.cancels <= 1);
    assert!(r.takes.is_empty(), "a stuck take must be cancelled");
}

#[test]
fn preroll_covers_the_detection_delay() {
    let Some(clip) = jfk() else { return };
    println!("-- detection delay (first sound to start_take) and what the ring has to cover");
    // The clip as it is, and with a slow fade-in: the worst case for an energy
    // detector is a word that starts softly.
    let faded = |ms: usize| -> Vec<f32> {
        let n = ms * MS;
        clip.iter()
            .enumerate()
            .map(|(i, v)| if i < n { v * i as f32 / n as f32 } else { *v })
            .collect()
    };
    let variants = [
        ("jfk", clip.clone()),
        ("jfk fade-in 300 ms", faded(300)),
        ("jfk fade-in 600 ms", faded(600)),
    ];
    let mut worst = 0.0f32;
    for (name, c) in &variants {
        let span = speech_span(c);
        for sens in 1..=5u8 {
            let sig = scene(c, 2000, 3000, room);
            let m = measure(
                &simulate(
                    &sig,
                    &Params {
                        sens,
                        ..Params::default()
                    },
                ),
                span,
                2000 * MS,
            );
            row(&format!("{name} sens {sens}"), &m);
            worst = worst.max(m.delay_ms);
            assert_eq!(m.cut_start_ms, 0.0);
        }
    }
    println!("longest delay from first sound to start_take: {worst:.0} ms");
    // The ring must hold that plus the hand-over to the pipeline (a few ms; 100 ms as margin).
    assert!(worst + 100.0 < super::NEEDED_PREROLL_MS as f32, "{worst}");
    // At the needed pre-roll nothing is cut; with a ring shorter than the delay it is.
    let span = speech_span(&clip);
    let sig = scene(&clip, 2000, 3000, room);
    let at = |preroll_ms| {
        measure(
            &simulate(
                &sig,
                &Params {
                    preroll_ms,
                    ..Params::default()
                },
            ),
            span,
            2000 * MS,
        )
    };
    let needed = at(super::NEEDED_PREROLL_MS);
    row("preroll = needed", &needed);
    assert_eq!(needed.cut_start_ms, 0.0);
    let tiny = at(40);
    row("preroll 40 ms", &tiny);
    assert!(
        tiny.cut_start_ms > 0.0,
        "the ring is what saves the first word"
    );
}

#[test]
fn pauses_inside_a_sentence_and_between_sentences() {
    let Some(clip) = jfk() else { return };
    let span = speech_span(&clip);
    let one = &clip[span.0..span.1];
    println!("-- two copies of the sentence with a gap; busy 1000 ms after each take");
    for gap in [400usize, 700, 1500, 3000] {
        let mut s = silence(1500);
        s.extend_from_slice(one);
        s.extend(silence(gap));
        s.extend_from_slice(one);
        s.extend(silence(3000));
        let b = room(s.len());
        add(&mut s, &b);
        let run = simulate(&s, &Params::default());
        let second_at = (1500 * MS + one.len() + gap * MS) as f32 / MS as f32;
        println!(
            "gap {gap:>4} ms: {} takes {:?}",
            run.takes.len(),
            run.takes
                .iter()
                .map(|t| (t.start_ms as i64, t.end_ms as i64))
                .collect::<Vec<_>>()
        );
        if gap >= 1500 {
            assert_eq!(run.takes.len(), 2, "gap {gap}");
            // The second sentence starts after the first take is pasted
            // (pending start): it is complete when the ring still reaches it.
            let t2 = &run.takes[1];
            println!(
                "   second sentence at {second_at:.0} ms, take starts {:.0} ms, cut {:.0} ms",
                t2.start_ms,
                (t2.start_ms - second_at).max(0.0)
            );
        }
        if gap <= 400 {
            assert_eq!(run.takes.len(), 1, "a short pause must not split the take");
        }
    }
}

#[test]
fn grace_is_part_of_the_wait_for_the_end() {
    let Some(clip) = jfk() else { return };
    let span = speech_span(&clip);
    let sig = scene(&clip, 1500, 3000, room);
    for grace in [0u32, 300, 800, 2000] {
        let m = measure(
            &simulate(
                &sig,
                &Params {
                    grace_ms: grace,
                    ..Params::default()
                },
            ),
            span,
            1500 * MS,
        );
        row(&format!("grace {grace} ms"), &m);
        assert_eq!(m.cut_end_ms, 0.0, "grace {grace}");
        // 900 ms total wait, but never less than 300 ms of silence before the stop.
        let want = (900u32.saturating_sub(grace)).max(300) + grace;
        assert!(
            (m.tail_ms - want as f32).abs() < 450.0,
            "grace {grace}: tail {} want about {want}",
            m.tail_ms
        );
    }
}

/// Real engine, real model: jfk.wav with silence and noise around it goes
/// through the same chain, and the take is transcribed.
/// `cargo test --release vad::scenarios::end_to_end -- --ignored --nocapture`
#[test]
#[ignore = "needs whisper-server and the model; run by hand"]
fn end_to_end_through_the_engine() {
    use crate::core::engine::Engine;
    use crate::core::events::EventBus;
    use crate::core::settings::Settings;
    use std::sync::Arc;
    let Some(clip) = jfk() else { return };
    let settings = Settings::default();
    let engine = Engine::new(Arc::new(EventBus::default()), std::env::temp_dir());
    let sig = scene(&clip, 2000, 3000, |n| {
        let mut b = room(n);
        add(&mut b, &white(n, -50.0, 21));
        b
    });
    let run = simulate(&sig, &Params::default());
    assert_eq!(run.takes.len(), 1);
    let take = &run.takes[0];
    println!(
        "take {:.0} to {:.0} ms ({} samples), detected at {:.0} ms",
        take.start_ms,
        take.end_ms,
        take.samples.len(),
        take.detected_ms
    );
    let t = engine
        .transcribe(&settings, &take.samples, None)
        .expect("transcribe");
    let text = crate::core::cleanup::clean(&t.text);
    println!("TEXT: {text}");
    engine.stop();
    let low = text.to_lowercase();
    assert!(low.contains("fellow americans"), "{text}");
    assert!(low.starts_with("and so"), "first words missing: {text}");
    assert!(low.contains("do for your country"), "{text}");
}

#[test]
#[ignore = "diagnostic dump"]
fn dump_levels() {
    use super::detect::Detector;
    let Some(clip) = jfk() else { return };
    let noise: f32 = std::env::var("DUMP_NOISE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(-80.0);
    let mut sig = scene(&clip, 1000, 1000, room);
    let n = sig.len();
    if noise > -80.0 {
        add(&mut sig, &white(n, noise, 11));
    }
    let mut d = Detector::new(Tuning::new(3, 300));
    let mut line = String::new();
    for (i, f) in sig.as_chunks::<F>().0.iter().enumerate() {
        let e = d.frame(f);
        if let Some(e) = e {
            println!("{:>6} ms edge {e:?}", i * 10);
        }
        if i % 10 == 0 {
            line.push_str(&format!("{:.0}/{:.0} ", d.level_db(), d.floor_db()));
            if i % 100 == 90 {
                println!("{:>6} ms: {line}", (i - 90) * 10);
                line.clear();
            }
        }
    }
}

/// Noise with a speech-like envelope (`hz` swings, always above zero), RMS in dBFS.
fn am_noise(n: usize, dbfs: f32, hz: f32, seed: u64) -> Vec<f32> {
    let mut w = white(n, dbfs, seed);
    for (i, v) in w.iter_mut().enumerate() {
        let t = i as f32 / 16_000.0;
        *v *= 1.0 + (2.0 * std::f32::consts::PI * hz * t).sin();
    }
    w
}

/// What a false start costs: noise events that trigger a take (sensitivity 5)
/// go through the real engine and the real cleanup rules, with the key-hold
/// time the pipeline would report.
/// `cargo test --release vad::scenarios::noise_takes -- --ignored --nocapture`
#[test]
#[ignore = "needs whisper-server and the model; run by hand"]
fn noise_takes_through_the_engine_and_cleanup() {
    use crate::core::audio::peak_window_rms;
    use crate::core::cleanup::{clean, drop_reason, AudioInfo};
    use crate::core::engine::Engine;
    use crate::core::events::EventBus;
    use crate::core::settings::Settings;
    use std::sync::Arc;
    let settings = Settings::default();
    let engine = Engine::new(Arc::new(EventBus::default()), std::env::temp_dir());
    let n = 16_000 * 8;
    let burst = |len_ms: usize, f: &dyn Fn(usize) -> f32| {
        let mut s = room(n);
        for i in 0..len_ms * MS {
            s[2 * 16_000 + i] += f(i);
        }
        s
    };
    let noise = white(n, -12.0, 5);
    let events: Vec<(&str, Vec<f32>)> = vec![
        ("cough, 2 pulses of 150 ms", {
            let mut s = room(n);
            for (k, at) in [2 * 16_000usize, 2 * 16_000 + 4800].iter().enumerate() {
                for i in 0..2400 {
                    s[at + i] += noise[i + k * 3000] * (-(i as f32) / 900.0).exp();
                }
            }
            s
        }),
        (
            "noise burst 400 ms, AM 5 Hz",
            burst(400, &|i| {
                am_noise(1, -20.0, 5.0, 1)[0] * 0.0
                    + noise[i]
                        * 0.2
                        * (1.0 + (2.0 * std::f32::consts::PI * 5.0 * i as f32 / 16_000.0).sin())
            }),
        ),
        (
            "door slam, 300 Hz, 600 ms",
            burst(600, &|i| {
                0.7 * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 16_000.0).sin()
                    * (-(i as f32) / 3000.0).exp()
            }),
        ),
        ("rustle 3 s, AM 6 Hz, -28 dBFS", {
            let mut s = room(n);
            let r = am_noise(3 * 16_000, -28.0, 6.0, 8);
            add(&mut s[2 * 16_000..], &r);
            s
        }),
    ];
    for (name, sig) in events {
        let run = simulate(
            &sig,
            &Params {
                sens: 5,
                ..Params::default()
            },
        );
        if run.takes.is_empty() {
            println!("{name:<32} no take started");
            continue;
        }
        for t in &run.takes {
            let text = engine
                .transcribe(&settings, &t.samples, None)
                .map(|t| t.text)
                .unwrap_or_else(|e| format!("<error {e}>"));
            let cleaned = clean(&text);
            let info = AudioInfo {
                held_ms: t.held_ms as u64,
                peak_rms: peak_window_rms(&t.samples, 480),
            };
            println!(
                "{name:<32} held {:>5.0} ms, text {:?} -> {}",
                t.held_ms,
                cleaned,
                drop_reason(&cleaned, info)
                    .map_or("PASTED".to_string(), |r| format!("dropped ({r})"))
            );
        }
    }
    engine.stop();
}
