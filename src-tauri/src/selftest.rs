//! `trispr-flow-lite.exe --selftest <wav>`: the dictation chain without
//! hotkey, paste or window. WAV -> mono -> 16 kHz -> engine -> cleanup ->
//! enabled text stages. Prints one JSON object with text and ms per stage.

use crate::core::audio::Captured;
use crate::core::cleanup::{self, AudioInfo};
use crate::core::engine::{self, Engine};
use crate::core::events::EventBus;
use crate::core::pipeline::TextStages;
use crate::core::settings::SettingsStore;
use crate::core::{data_dir, logging, platform};
use crate::modules::{self, ModuleContext, Registry};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 10_000.0).round() / 10.0
}

/// Mono f32 and the file's rate and channel count.
pub fn read_wav(path: &str) -> Result<(Vec<f32>, u32, u16), String> {
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{path}: {e}"))?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().filter_map(Result::ok).collect(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>()
                .filter_map(Result::ok)
                .map(|s| s as f32 * scale)
                .collect()
        }
    };
    let mono = interleaved
        .chunks(ch)
        .map(|f| f.iter().sum::<f32>() / ch as f32)
        .collect();
    Ok((mono, spec.sample_rate, spec.channels))
}

pub fn run(path: Option<&str>) -> i32 {
    platform::attach_parent_console();
    let out = match path {
        Some(p) => chain(p).unwrap_or_else(|e| json!({ "ok": false, "error": e })),
        None => json!({ "ok": false, "error": "usage: trispr-flow-lite --selftest <file.wav>" }),
    };
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    i32::from(out["ok"] != Value::Bool(true))
}

fn chain(path: &str) -> Result<Value, String> {
    let total = Instant::now();
    let dir = data_dir();
    logging::init(&dir.join("logs"), false);
    let settings = Arc::new(SettingsStore::load(dir.join("settings.json")));
    let s = settings.get();
    let paths = engine::resolve_paths(&s);

    let t = Instant::now();
    let (mono, rate, channels) = read_wav(path)?;
    let load_ms = ms(t);

    let t = Instant::now();
    let captured = Captured::from_device(&mono, rate);
    let resample_ms = ms(t);

    let bus = Arc::new(EventBus::default());
    let engine = Engine::new(bus.clone(), dir.join("logs"));
    let registry = Registry::new(modules::all());
    registry.start(ModuleContext {
        app: None,
        settings,
        bus,
        data_dir: dir.clone(),
    });
    let t = Instant::now();
    let started = engine.ensure_running(&s);
    let engine_start_ms = ms(t);
    let port = started?;

    let t = Instant::now();
    let prompt = registry.engine_prompt();
    let raw = engine.transcribe(&s, &captured.samples, prompt.as_deref());
    let transcribe_ms = ms(t);
    let t = Instant::now();
    let raw2 = engine.transcribe(&s, &captured.samples, prompt.as_deref());
    let transcribe_warm_ms = ms(t);
    engine.stop();
    let transcript = raw?;
    let raw = transcript.text;

    let t = Instant::now();
    let text = cleanup::clean(&raw);
    let dropped = cleanup::drop_reason(
        &text,
        AudioInfo {
            held_ms: captured.duration_ms(),
            peak_rms: captured.peak_rms,
        },
    );
    let cleanup_ms = ms(t);

    let (text, refine_ms) = if registry.has_stage() && dropped.is_none() {
        let t = Instant::now();
        let out = registry.run(&text);
        (out, Some(ms(t)))
    } else {
        (text, None)
    };
    let modules = registry.infos();
    registry.shutdown_all();

    Ok(json!({
        "ok": dropped.is_none() && !text.is_empty(),
        "file": path,
        "audio": { "rate": rate, "channels": channels, "duration_ms": captured.duration_ms(), "peak_rms": captured.peak_rms },
        "raw": raw,
        "text": text,
        "dropped": dropped,
        "deterministic": raw2.as_ref().map(|t| t.text.as_str()) == Ok(raw.as_str()),
        "language": transcript.language,
        "ms": {
            "load_wav": load_ms,
            "resample": resample_ms,
            "engine_start": engine_start_ms,
            "transcribe_first": transcribe_ms,
            "transcribe_warm": transcribe_warm_ms,
            "cleanup": cleanup_ms,
            "refinement": refine_ms,
            "total": ms(total),
        },
        "engine": { "exe": paths.exe, "model": paths.model, "port": port },
        "modules": modules,
    }))
}
