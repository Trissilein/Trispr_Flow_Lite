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
                    lock(&r2).push((u, m));
                }
            }
        });
        Self { child, rows }
    }

    /// (mean util, max util, min MiB, max MiB, samples)
    fn finish(mut self) -> (f32, u32, u32, u32, usize) {
        let _ = self.child.kill();
        let rows = lock(&self.rows).clone();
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
            lock(&s2).push((Instant::now(), text.clone()));
        }
    });
    let backend: Arc<dyn Backend> = Arc::new(EngineBackend {
        engine: engine.clone(),
        settings: Arc::new(SettingsStore::in_memory(settings.clone())),
    });

    println!("\nlen_s | base_ms | with_ms | same | requests answers skipped mean_ms interval_ms | gpu mean/max % | vram MiB");
    for secs in [2.5f32, 4.0, 5.5, 7.0, 8.5, 11.0] {
        let take = &wav[..((secs * 16000.0) as usize).min(wav.len())];
        // Without the module: release, grace, final.
        std::thread::sleep(Duration::from_millis(300));
        let base = final_ms(&engine, &settings, take);

        // With the module: the take streams in real time.
        lock(&seen).clear();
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
        let stats = lock(&CURRENT).as_ref().map(|t| {
            let s = lock(&t.session);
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
        for (at, text) in lock(&seen).iter() {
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
