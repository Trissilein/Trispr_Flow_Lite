//! Headless self-tests. No hotkey, no paste, no window; one JSON object out.
//!
//! `--selftest <wav>`: WAV -> mono -> 16 kHz -> engine, then the real state
//! machine (`pipeline::Machine`: cleanup, enabled text stages in their real
//! order, a paste that does nothing). Its events except state and level go
//! on the bus so modules (History) react as in the app; module queues are
//! drained before the end. The JSON carries the `dictation_done` protocol.
//!
//! `--selftest <wav> --live`: the whole running chain without a microphone.
//! The WAV, with 2 s of silence before and after, is fed in real time into
//! `Capture` (`spawn_fed`), mic mode "always open", hands-free (`vad`) on in
//! memory. Tap -> VAD -> pipeline -> engine -> cleanup -> stages -> a paste
//! that only records the text. Reports takes, texts and timings.

use crate::core::audio::{AudioConfig, Capture, Captured};
use crate::core::dictation::Dictation;
use crate::core::engine::Engine;
use crate::core::events::{Event, EventBus};
use crate::core::pipeline::{
    Action, Deps, Input, Machine, Pipeline, PipelineState, StageKind, TextStages,
};
use crate::core::settings::{MicMode, SettingsStore};
use crate::core::{data_dir, logging, platform, CoreHandles};
use crate::modules::{self, ModuleContext, Registry};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FLUSH: Duration = Duration::from_secs(5);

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

/// `kill_engine` (`--kill-engine`): end the engine process hard after its
/// warm-up, before the transcription; the text must still come (one restart).
pub fn run(path: Option<&str>, live: bool, kill_engine: bool) -> i32 {
    platform::attach_parent_console();
    let out = match path {
        Some(p) if live => live_chain(p).unwrap_or_else(|e| json!({ "ok": false, "error": e })),
        Some(p) => chain(p, kill_engine).unwrap_or_else(|e| json!({ "ok": false, "error": e })),
        None => {
            json!({ "ok": false, "error": "usage: trispr-flow-lite --selftest <file.wav> [--live | --kill-engine]" })
        }
    };
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    i32::from(out["ok"] != Value::Bool(true))
}

fn start_modules(
    settings: &Arc<SettingsStore>,
    bus: &Arc<EventBus>,
    dir: &std::path::Path,
) -> Arc<Registry> {
    let registry = Registry::new(modules::all());
    registry.start(ModuleContext {
        app: None,
        settings: settings.clone(),
        bus: bus.clone(),
        data_dir: dir.to_path_buf(),
    });
    registry
}

fn chain(path: &str, kill_engine: bool) -> Result<Value, String> {
    let total = Instant::now();
    let dir = data_dir();
    logging::init(&dir.join("logs"), false);
    let settings = Arc::new(SettingsStore::load(dir.join("settings.json")));
    let s = settings.get();

    let t = Instant::now();
    let (mut mono, rate, channels) = read_wav(path)?;
    let load_ms = ms(t);
    // The microphone boost, as the capture applies it.
    crate::core::audio::apply_gain(&mut mono, s.mic_gain_db);

    let t = Instant::now();
    let captured = Captured::from_device(&mono, rate);
    let resample_ms = ms(t);

    let bus = Arc::new(EventBus::default());
    let engine = Engine::new(bus.clone(), dir.join("logs"));
    let registry = start_modules(&settings, &bus, &dir);
    let paths = engine.paths(&s);
    let t = Instant::now();
    let started = engine.ensure_running(&s);
    let engine_start_ms = ms(t);
    let port = started?;

    if kill_engine {
        engine.kill_child_for_test();
    }
    let restarts = std::sync::atomic::AtomicU32::new(0);
    let count = || {
        restarts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    };
    let t = Instant::now();
    let prompt = registry.engine_prompt();
    let first = engine.transcribe_with(&s, &captured.samples, prompt.as_deref(), &count);
    let restarts = restarts.into_inner();
    let transcribe_ms = ms(t);
    let t = Instant::now();
    let second = engine.transcribe(&s, &captured.samples, prompt.as_deref());
    let transcribe_warm_ms = ms(t);
    // While the engine runs: its video memory counts as the app's.
    let system = platform::system_stats();
    engine.stop();
    let transcript = first?;
    let deterministic = second.as_ref().map(|t| t.text.as_str()) == Ok(transcript.text.as_str());

    // The app's state machine: a key held for the length of the WAV.
    let kind = if registry.visible_stage() {
        StageKind::Visible
    } else if registry.has_stage() {
        StageKind::Silent
    } else {
        StageKind::None
    };
    let mut machine = Machine::default();
    let mut inputs = VecDeque::from([
        Input::PttDown { at_ms: 0 },
        Input::PttUp {
            at_ms: captured.duration_ms(),
        },
        Input::Captured(captured.clone()),
    ]);
    let (mut stages_ms, mut done) = (0.0, None::<Dictation>);
    while let Some(input) = inputs.pop_front() {
        for action in machine.on(input, kind) {
            match action {
                Action::Transcribe(_) => {
                    for _ in 0..restarts {
                        inputs.push_back(Input::EngineRestarted);
                    }
                    inputs.push_back(Input::Transcribed(Ok(transcript.clone())))
                }
                Action::Refine(text) => {
                    let t = Instant::now();
                    let (text, traces) = registry.run_traced(&text);
                    stages_ms = ms(t);
                    inputs.push_back(Input::Refined(text, traces));
                }
                Action::Paste(_) => inputs.push_back(Input::Pasted(Ok(None))),
                Action::Publish(Event::DictationDone(d)) => {
                    done = Some((*d).clone());
                    bus.publish(Event::DictationDone(d));
                }
                Action::Publish(Event::StateChanged { .. } | Event::Level { .. }) => {}
                Action::Publish(e) => bus.publish(e),
                _ => {}
            }
        }
    }
    let d = done.ok_or("the state machine ended without dictation_done")?;
    let flushed = registry.flush(FLUSH);
    let registry_tech = registry.tech_info();
    let modules = registry.infos();
    registry.shutdown_all();

    Ok(json!({
        "ok": d.outcome == "pasted" && d.text.as_deref().is_some_and(|t| !t.is_empty()),
        "file": path,
        "audio": { "rate": rate, "channels": channels, "duration_ms": captured.duration_ms(), "peak_rms": captured.peak_rms, "voiced_ms": captured.voiced_ms },
        "raw": d.raw,
        "text": d.text,
        "dropped": (d.outcome == "dropped").then_some(&d.reason),
        "language": d.language,
        "deterministic": deterministic,
        "prompt": prompt,
        "stages": d.stages,
        "stages_state": match kind { StageKind::Silent => "silent (no Refining)", StageKind::None => "none", StageKind::Visible => "Refining" },
        "dictation": d,
        "modules_flushed": flushed,
        "ms": {
            "load_wav": load_ms,
            "resample": resample_ms,
            "engine_start": engine_start_ms,
            "transcribe_first": transcribe_ms,
            "transcribe_warm": transcribe_warm_ms,
            "stages": stages_ms,
            "total": ms(total),
        },
        "engine_killed": kill_engine,
        "engine": { "exe": paths.exe, "model": paths.model, "port": port, "info": engine.info(&s) },
        "modules": modules,
        "tech": registry_tech,
        "system": system,
    }))
}

#[derive(Default)]
struct Seen {
    takes: usize,
    texts: Vec<String>,
    dropped: Vec<String>,
    errors: Vec<String>,
    states: Vec<PipelineState>,
    dictations: Vec<Dictation>,
}

fn live_chain(path: &str) -> Result<Value, String> {
    let total = Instant::now();
    let dir = data_dir();
    logging::init(&dir.join("logs"), false);
    // The user's settings, with mic mode A and hands-free on, in memory only.
    let file = SettingsStore::load(dir.join("settings.json"));
    let mut s = file.get();
    s.mic_mode = MicMode::AlwaysOpen;
    let mut vad = s
        .modules
        .get("vad")
        .cloned()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    vad["enabled"] = json!(true);
    s.modules.insert("vad".into(), vad);
    let settings = Arc::new(SettingsStore::in_memory(s.clone()));
    if !modules::all().iter().any(|m| m.name() == "vad") {
        return Err("this build has no hands-free module (vad)".into());
    }

    let (mono, rate, _) = read_wav(path)?;
    let pad = vec![0.0f32; rate as usize * 2];
    let mut fed = pad.clone();
    fed.extend_from_slice(&mono);
    fed.extend_from_slice(&pad);
    let audio_ms = fed.len() as u64 * 1000 / rate as u64;

    let bus = Arc::new(EventBus::default());
    let engine = Engine::new(bus.clone(), dir.join("logs"));
    let (capture, done) = Capture::spawn_fed(
        AudioConfig {
            mode: MicMode::AlwaysOpen,
            device: None,
            preroll_ms: s.preroll_ms,
        },
        fed,
        rate,
    );
    capture.set_gain_db(s.mic_gain_db);
    let registry = Registry::new(modules::all());
    let pasted = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = pasted.clone();
    let pipeline = Pipeline::spawn(Deps {
        capture: capture.clone(),
        engine: engine.clone(),
        settings: settings.clone(),
        bus: bus.clone(),
        stages: registry.clone(),
        paste: Arc::new(move |text: &str| {
            sink.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(text.to_string());
            Ok(None)
        }),
    });
    bus.attach(CoreHandles {
        pipeline: pipeline.clone(),
        engine: engine.clone(),
        capture: capture.clone(),
    });
    let seen = Arc::new(Mutex::new(Seen::default()));
    let log = seen.clone();
    bus.subscribe(move |e| {
        let mut s = log.lock().unwrap_or_else(|p| p.into_inner());
        match e {
            Event::StateChanged { state } => {
                if *state == PipelineState::Recording {
                    s.takes += 1;
                }
                s.states.push(*state);
            }
            Event::TextReady { text, .. } => s.texts.push(text.clone()),
            Event::Dropped { reason } => s.dropped.push(reason.clone()),
            Event::Error { stage, message } => s.errors.push(format!("{stage}: {message}")),
            Event::DictationDone(d) => s.dictations.push((**d).clone()),
            _ => {}
        }
    });
    registry.start(ModuleContext {
        app: None,
        settings: settings.clone(),
        bus: bus.clone(),
        data_dir: dir.clone(),
    });
    // Load the model before the speech starts, as a warm app would have it.
    let t = Instant::now();
    engine.ensure_running(&s)?;
    let engine_start_ms = ms(t);

    let _ = done.recv_timeout(Duration::from_millis(audio_ms + 10_000));
    // Then wait until the pipeline has been idle for a second (max 60 s).
    let until = Instant::now() + Duration::from_secs(60);
    let mut idle_since: Option<Instant> = None;
    while Instant::now() < until {
        if pipeline.state() == PipelineState::Idle {
            let since = *idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_secs(1) {
                break;
            }
        } else {
            idle_since = None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let flushed = registry.flush(FLUSH);
    let modules = registry.infos();
    registry.shutdown_all();
    engine.stop();

    let seen = seen.lock().unwrap_or_else(|p| p.into_inner());
    let pasted = pasted.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let first = pasted.first().map(|t| t.to_lowercase()).unwrap_or_default();
    let starts_complete = first.starts_with("and so");
    Ok(json!({
        "ok": seen.takes == 1 && pasted.len() == 1 && starts_complete && seen.errors.is_empty(),
        "file": path,
        "fed_ms": audio_ms,
        "silence_around_ms": 2000,
        "takes": seen.takes,
        "pasted": pasted,
        "texts": seen.texts,
        "dropped": seen.dropped,
        "errors": seen.errors,
        "first_words_kept": starts_complete,
        "states": seen.states,
        "dictations": seen.dictations,
        "stats": pipeline.stats(),
        "modules_flushed": flushed,
        "ms": { "engine_start": engine_start_ms, "total": ms(total) },
        "modules": modules,
    }))
}
