//! Measurement with the real whisper-server (ignored by default; needs the
//! engine pack, the model and `jfk.wav`):
//!
//! ```text
//! TFL_ENGINE_DIR=<pack> TFL_JFK=<jfk.wav> cargo test real_engine -- --ignored --nocapture
//! ```
//!
//! Feeds the clip as a frame stream in real time (10 ms per frame) through
//! the module's own take logic, with the engine as backend. For several take
//! lengths it prints the preview texts with timestamps, the request count and
//! mean duration, GPU load and VRAM (nvidia-smi), and the time of the final
//! transcription of the whole take with and without the module running.

use super::*;
use crate::core::settings::Settings;
use crate::modules::ModuleContext;
use serde_json::json;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::sync_channel;

fn load(path: &str) -> Vec<f32> {
    let mut r = hound::WavReader::open(path).expect("jfk.wav");
    assert_eq!(r.spec().sample_rate, 16_000);
    r.samples::<i16>()
        .map(|s| s.unwrap() as f32 / 32768.0)
        .collect()
}

/// (util %, MiB) samples of the GPU while the guard lives.
struct Gpu {
    child: std::process::Child,
    rows: Arc<Mutex<Vec<(u32, u32)>>>,
}

impl Gpu {
    fn start() -> Self {
        let mut child = Command::new("nvidia-smi")
            .args([
                "--query-gpu=utilization.gpu,memory.used",
                "--format=csv,noheader,nounits",
                "-lms",
                "100",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .expect("nvidia-smi");
        let out = child.stdout.take().unwrap();
        let rows = Arc::new(Mutex::new(Vec::new()));
        let r2 = rows.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let mut p = line
                    .split(',')
                    .map(|v| v.trim().parse::<u32>().unwrap_or(0));
                if let (Some(u), Some(m)) = (p.next(), p.next()) {
                    r2.locked().push((u, m));
                }
            }
        });
        Self { child, rows }
    }

    /// (mean util, max util, min MiB, max MiB, samples)
    fn finish(mut self) -> (f32, u32, u32, u32, usize) {
        let _ = self.child.kill();
        let rows = self.rows.locked().clone();
        let n = rows.len().max(1);
        (
            rows.iter().map(|r| r.0).sum::<u32>() as f32 / n as f32,
            rows.iter().map(|r| r.0).max().unwrap_or(0),
            rows.iter().map(|r| r.1).min().unwrap_or(0),
            rows.iter().map(|r| r.1).max().unwrap_or(0),
            rows.len(),
        )
    }
}

/// The final transcription as the pipeline does it, `grace_ms` after release.
fn final_ms(engine: &Arc<Engine>, s: &Settings, samples: &[f32]) -> (u128, String) {
    let t = Instant::now();
    let text = engine.transcribe(s, samples, None).expect("final").text;
    (t.elapsed().as_millis(), text)
}

#[test]
#[ignore = "needs the engine pack, model and jfk.wav; run by hand"]
fn real_engine() {
    let wav = load(&std::env::var("TFL_JFK").expect("TFL_JFK=<path to jfk.wav>"));
    let dir = std::env::temp_dir().join("tfl-live-real");
    let bus = Arc::new(EventBus::default());
    let engine = Engine::new(bus.clone(), dir.join("logs"));
    let settings = Settings::default();
    let port = engine.ensure_running(&settings).expect("engine");
    println!(
        "engine on port {port}, jfk.wav {:.2} s",
        wav.len() as f64 / 16000.0
    );

    // Cold-cache effects: two untimed requests first.
    for _ in 0..2 {
        final_ms(&engine, &settings, &wav);
    }
    let idle = {
        let g = Gpu::start();
        std::thread::sleep(Duration::from_millis(4000));
        g.finish()
    };
    println!(
        "engine loaded, idle: gpu mean {:.1} % max {} %, vram {}-{} MiB ({} samples)",
        idle.0, idle.1, idle.2, idle.3, idle.4
    );

    let seen: Arc<Mutex<Vec<(Instant, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    bus.subscribe(move |e| {
        if let Event::Partial { text } = e {
            s2.locked().push((Instant::now(), text.clone()));
        }
    });
    let backend: Arc<dyn Backend> = Arc::new(EngineBackend {
        engine: engine.clone(),
        settings: Arc::new(SettingsStore::in_memory(settings.clone())),
        prompt: None,
    });

    println!("\nlen_s | base_ms | with_ms | same | requests answers skipped mean_ms interval_ms | gpu mean/max % | vram MiB");
    for secs in [2.5f32, 4.0, 5.5, 7.0, 8.5, 11.0] {
        let take = &wav[..((secs * 16000.0) as usize).min(wav.len())];
        // Without the module: release, grace, final.
        std::thread::sleep(Duration::from_millis(300));
        let base = final_ms(&engine, &settings, take);

        // With the module: the take streams in real time.
        seen.locked().clear();
        PUBLISHED.store(false, Ordering::Relaxed);
        TOO_SLOW.store(false, Ordering::Relaxed);
        let (tx, rx) = sync_channel::<Arc<[f32]>>(256);
        let t0 = Instant::now();
        let gpu = Gpu::start();
        on_state(PipelineState::Recording, &bus, || {
            Some((rx, backend.clone()))
        });
        for (i, c) in take.chunks(160).enumerate() {
            let due = t0 + Duration::from_millis(10 * i as u64);
            if let Some(w) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(w);
            }
            tx.send(Arc::from(c)).unwrap();
        }
        // GPU figures cover the preview only (up to the release).
        let g = gpu.finish();
        // Key released: the pipeline leaves Recording, the grace time runs.
        on_state(PipelineState::Transcribing, &bus, || None);
        std::thread::sleep(Duration::from_millis(300));
        let with = final_ms(&engine, &settings, take);
        let stats = CURRENT.locked().as_ref().map(|t| {
            let s = t.session.locked();
            (s.stats.clone(), s.interval_ms())
        });
        let (st, interval) = stats.unwrap();
        let mean = if st.answers > 0 {
            st.total_ms / st.answers as u64
        } else {
            0
        };
        println!(
            "{secs:5.1} | {:7} | {:7} | {:4} | {:8} {:7} {:7} {:7} {:11} | {:5.1}/{:3}      | {}-{}",
            base.0,
            with.0,
            base.1 == with.1,
            st.requests,
            st.answers,
            st.skipped,
            mean,
            interval,
            g.0,
            g.1,
            g.2,
            g.3
        );
        println!("      final text: {:?}", with.1);
        for (at, text) in seen.locked().iter() {
            println!(
                "      partial +{:5} ms: {text:?}",
                at.duration_since(t0).as_millis()
            );
        }
    }

    // Worst case: a background request is in flight when the dictation starts
    // (release with no grace time). Plain engine calls, no module.
    println!(
        "
dictation behind a background request of the whole clip (no grace):"
    );
    let mut alone = Vec::new();
    let mut behind = Vec::new();
    for _ in 0..8 {
        alone.push(final_ms(&engine, &settings, &wav).0);
        let (e2, s2, w2) = (engine.clone(), settings.clone(), wav.clone());
        let bg = std::thread::spawn(move || {
            let t = Instant::now();
            let r = e2.transcribe_background(&s2, &w2, None);
            (t.elapsed().as_millis(), r.is_ok())
        });
        std::thread::sleep(Duration::from_millis(15));
        behind.push(final_ms(&engine, &settings, &wav).0);
        let (bg_ms, ok) = bg.join().unwrap();
        println!(
            "  background {bg_ms} ms (ok {ok}), dictation {} ms, alone {}",
            behind.last().unwrap(),
            alone.last().unwrap()
        );
    }
    println!(
        "  dictation alone: {alone:?}
  dictation behind a request: {behind:?}"
    );
    engine.stop();
}

/// The whole chain: fed `Capture` (mic mode A) -> `Pipeline` -> engine, with the
/// module on or off. The take is started and ended like the toggle key does it.
/// Prints, per run, the take length the pipeline recorded, the audio the preview
/// saw, the partial texts with time since the start of the take, the time from
/// release to the final text, and the final text.
#[test]
#[ignore = "needs the engine pack, model and jfk.wav; run by hand"]
fn pipeline_end_to_end() {
    use crate::core::audio::{AudioConfig, Capture};
    use crate::core::pipeline::{Deps, Pipeline};
    use crate::core::settings::MicMode;
    use crate::core::CoreHandles;
    use crate::modules::Registry;

    let wav = load(&std::env::var("TFL_JFK").expect("TFL_JFK=<path to jfk.wav>"));
    let dir = std::env::temp_dir().join("tfl-live-e2e");
    let engine_bus = Arc::new(EventBus::default());
    let engine = Engine::new(engine_bus, dir.join("logs"));
    // TFL_MIC_MODE=b: push-to-talk mode (no pre-roll, stream open during the take only).
    let mode = if std::env::var("TFL_MIC_MODE").is_ok_and(|v| v == "b") {
        MicMode::PushToTalk
    } else {
        MicMode::AlwaysOpen
    };
    let runs: usize = std::env::var("TFL_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6);
    let mut base = Settings {
        mic_mode: mode,
        ..Settings::default()
    };
    for m in crate::modules::all() {
        base.modules
            .insert(m.name().into(), json!({ "enabled": false }));
    }
    engine.ensure_running(&base).expect("engine");
    for _ in 0..2 {
        final_ms(&engine, &base, &wav);
    }

    println!(
        "\nrun | module | take_ms | preview saw ms | requests | release->text ms | final text"
    );
    for run in 0..runs {
        let on = run % 2 == 1;
        let mut s = base.clone();
        s.modules.insert(NAME.into(), json!({ "enabled": on }));
        let settings = Arc::new(SettingsStore::in_memory(s.clone()));
        let bus = Arc::new(EventBus::default());
        let (capture, fed) = Capture::spawn_fed(
            AudioConfig {
                mode,
                device: None,
                preroll_ms: s.preroll_ms,
            },
            wav.clone(),
            16_000,
        );
        let registry = Registry::new(crate::modules::all());
        let pipeline = Pipeline::spawn(Deps {
            capture: capture.clone(),
            engine: engine.clone(),
            settings: settings.clone(),
            bus: bus.clone(),
            stages: registry.clone(),
            paste: Arc::new(|_| Ok(None)),
        });
        bus.attach(CoreHandles {
            pipeline: pipeline.clone(),
            engine: engine.clone(),
            capture: capture.clone(),
        });
        let log: Arc<Mutex<Vec<(Instant, Event)>>> = Arc::new(Mutex::new(Vec::new()));
        let l2 = log.clone();
        bus.subscribe(move |e| {
            if matches!(e, Event::Partial { .. } | Event::TextReady { .. }) {
                l2.locked().push((Instant::now(), e.clone()));
            }
        });
        registry.start(ModuleContext {
            app: None,
            settings,
            bus: bus.clone(),
            data_dir: dir.clone(),
        });
        PUBLISHED.store(false, Ordering::Relaxed);
        TOO_SLOW.store(false, Ordering::Relaxed);
        // The feed starts now; so does the take.
        let t0 = Instant::now();
        // TFL_START_DELAY_MS: the key is pressed this long after the speech
        // began; in mode A the ring (pre-roll) holds that part.
        let delay: u64 = std::env::var("TFL_START_DELAY_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        std::thread::sleep(Duration::from_millis(delay));
        pipeline.start_take();
        let _ = fed.recv_timeout(Duration::from_secs(20));
        // Feed done (11 s): release.
        let released = Instant::now();
        pipeline.stop_take();
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until
            && !log
                .locked()
                .iter()
                .any(|(_, e)| matches!(e, Event::TextReady { .. }))
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        let log = log.locked().clone();
        let (text, take_ms, text_at) = log
            .iter()
            .find_map(|(at, e)| match e {
                Event::TextReady {
                    text, duration_ms, ..
                } => Some((text.clone(), *duration_ms, *at)),
                _ => None,
            })
            .expect("no final text");
        let (saw, requests) = match CURRENT.locked().as_ref() {
            Some(t) if on => {
                let s = t.session.locked();
                (s.audio_ms(), s.stats.requests)
            }
            _ => (0, 0),
        };
        println!(
            "{run:3} | {:6} | {take_ms:7} | {saw:14} | {requests:8} | {:16} | {text:?}",
            if on { "on" } else { "off" },
            text_at.duration_since(released).as_millis()
        );
        for (at, e) in &log {
            if let Event::Partial { text } = e {
                println!(
                    "      partial +{:5} ms: {text:?}",
                    at.duration_since(t0).as_millis()
                );
            }
        }
        registry.flush(Duration::from_secs(5));
        registry.shutdown_all();
        std::thread::sleep(Duration::from_millis(500));
    }
    engine.stop();
}

/// A take longer than the window: the clip three times with a second of silence
/// between. Prints the preview as it grows and compares its last text with the
/// engine's answer for the whole take.
#[test]
#[ignore = "needs the engine pack, model and jfk.wav; run by hand"]
fn long_take_slides() {
    let wav = load(&std::env::var("TFL_JFK").expect("TFL_JFK=<path to jfk.wav>"));
    let mut take = Vec::new();
    for _ in 0..3 {
        take.extend_from_slice(&wav);
        take.extend(std::iter::repeat_n(0.0f32, 16_000));
    }
    let dir = std::env::temp_dir().join("tfl-live-long");
    let bus = Arc::new(EventBus::default());
    let engine = Engine::new(bus.clone(), dir.join("logs"));
    let settings = Settings::default();
    engine.ensure_running(&settings).expect("engine");
    final_ms(&engine, &settings, &wav);
    let seen: Arc<Mutex<Vec<(Instant, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    bus.subscribe(move |e| {
        if let Event::Partial { text } = e {
            s2.locked().push((Instant::now(), text.clone()));
        }
    });
    let backend: Arc<dyn Backend> = Arc::new(EngineBackend {
        engine: engine.clone(),
        settings: Arc::new(SettingsStore::in_memory(settings.clone())),
        prompt: None,
    });
    PUBLISHED.store(false, Ordering::Relaxed);
    TOO_SLOW.store(false, Ordering::Relaxed);
    let (tx, rx) = sync_channel::<Arc<[f32]>>(256);
    let t0 = Instant::now();
    on_state(PipelineState::Recording, &bus, || {
        Some((rx, backend.clone()))
    });
    for (i, c) in take.chunks(160).enumerate() {
        let due = t0 + Duration::from_millis(10 * i as u64);
        if let Some(w) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(w);
        }
        tx.send(Arc::from(c)).unwrap();
    }
    std::thread::sleep(Duration::from_millis(1500));
    on_state(PipelineState::Transcribing, &bus, || None);
    let (st, interval) = {
        let t = CURRENT.locked().clone().unwrap();
        let s = t.session.locked();
        (s.stats.clone(), s.interval_ms())
    };
    println!(
        "take {:.1} s: {} requests, {} answers, {} skipped, mean {} ms, last {} ms, interval {interval} ms",
        take.len() as f64 / 16000.0,
        st.requests,
        st.answers,
        st.skipped,
        st.total_ms / st.answers.max(1) as u64,
        st.last_ms
    );
    for (at, text) in seen.locked().iter() {
        println!("  +{:5} ms: {text:?}", at.duration_since(t0).as_millis());
    }
    let whole = engine.transcribe(&settings, &take, None).unwrap().text;
    println!("engine, whole take: {whole:?}");
    engine.stop();
}
