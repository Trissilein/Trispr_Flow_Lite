//! Headless self-tests: no hotkey, no paste, no window; one JSON object out.
//!
//! `--selftest <wav>`: WAV -> 16 kHz -> engine, then the real state machine
//! (cleanup, enabled text stages in order, a paste that does nothing); its
//! events except state and level go on the bus, so modules (History) react
//! as in the app. `--kill-engine` ends the engine after its warm-up: the
//! text must still come with one restart. `--live`: the WAV with 2 s of
//! silence around it is fed in real time into `Capture` (mode A, hands-free
//! on in memory): tap -> VAD -> pipeline -> engine -> stages -> paste.
//! `--free`: after the take, "Free memory" and one more take (see `free_and_again`).

use crate::core::audio::{apply_gain, AudioConfig, Capture, Captured};
use crate::core::dictation::Dictation;
use crate::core::engine::Engine;
use crate::core::events::{Event, EventBus};
use crate::core::pipeline::{
    Action, Deps, Input, Machine, Pipeline, PipelineState, StageKind, TextStages,
};
use crate::core::settings::{parse_tolerant, MicMode, Settings, SettingsStore};
use crate::core::{data_dir, logging, platform, CoreHandles, Lock};
use crate::modules::{self, ModuleContext, Registry};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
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
            let s = r.samples::<i32>().filter_map(Result::ok);
            s.map(|s| s as f32 * scale).collect()
        }
    };
    let mono = interleaved
        .chunks(ch)
        .map(|f| f.iter().sum::<f32>() / ch as f32);
    Ok((mono.collect(), spec.sample_rate, spec.channels))
}

/// `args` follow `--selftest`: the file, then the flags.
pub fn run(args: &[String]) -> i32 {
    platform::attach_parent_console();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let out = match args.first() {
        Some(p) if flag("--live") => live_chain(p),
        Some(p) => chain(p, flag("--kill-engine"), flag("--free")),
        None => Err(
            "usage: trispr-flow-lite --selftest <file.wav> [--live | --kill-engine | --free]"
                .into(),
        ),
    }
    .unwrap_or_else(|e| json!({ "ok": false, "error": e }));
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    i32::from(out["ok"] != Value::Bool(true))
}

/// The user's settings read into memory: `settings.json` is not written
/// (`SettingsStore::load` would) and History is off, so a self-test never
/// lands in the real history.
fn user_settings(dir: &Path) -> Settings {
    let text = std::fs::read_to_string(dir.join("settings.json")).unwrap_or_default();
    let mut s = parse_tolerant(&text).unwrap_or_default();
    enable(&mut s, "history", false);
    s
}

fn enable(s: &mut Settings, module: &str, on: bool) {
    let m = s.modules.entry(module.into()).or_insert_with(|| json!({}));
    if !m.is_object() {
        *m = json!({});
    }
    m["enabled"] = json!(on);
}

fn context(settings: &Arc<SettingsStore>, bus: &Arc<EventBus>, dir: &Path) -> ModuleContext {
    ModuleContext {
        app: None,
        settings: settings.clone(),
        bus: bus.clone(),
        data_dir: dir.to_path_buf(),
    }
}

/// `--free`: what "Free memory" does after the dictation (processes of this
/// app before and after), then the next take as the app runs it: `Recording`
/// warms the stages up, the engine starts on the request.
fn free_and_again(
    engine: &Arc<Engine>,
    registry: &Registry,
    bus: &EventBus,
    captured: &Captured,
    s: &Settings,
) -> Value {
    let names = |st: &platform::SystemStats| -> Vec<String> {
        st.processes.iter().map(|p| p.name.clone()).collect()
    };
    let before = platform::system_stats();
    let refused = crate::app::free_memory_now(PipelineState::Recording, engine, registry).err();
    let freed = crate::app::free_memory_now(PipelineState::Idle, engine, registry);
    let after = platform::system_stats();
    let t = Instant::now();
    bus.publish(Event::StateChanged {
        state: PipelineState::Recording,
    });
    let prompt = registry.engine_prompt();
    let next = engine
        .transcribe_with(s, &captured.samples, prompt.as_deref(), &|| {})
        .map(|tr| registry.run_traced(&crate::core::cleanup::clean(&tr.text)));
    let (ok, stages) = match &next {
        Ok((text, stages)) => (!text.is_empty(), json!(stages)),
        Err(e) => (false, json!(e)),
    };
    json!({
        "ok": ok && freed.is_ok() && refused.is_some() && after.processes.len() == 1,
        "refused_while_recording": refused, "freed": freed.err(),
        "processes_before": names(&before), "processes_after": names(&after),
        "vram_app_mb_before": before.vram_app_mb, "vram_app_mb_after": after.vram_app_mb,
        "next_take": { "stages": stages, "ms": ms(t) },
    })
}

fn chain(path: &str, kill_engine: bool, free: bool) -> Result<Value, String> {
    let total = Instant::now();
    let dir = data_dir();
    logging::init(&dir.join("logs"));
    let s = user_settings(&dir);
    let settings = Arc::new(SettingsStore::in_memory(s.clone()));

    let t = Instant::now();
    let (mut mono, rate, channels) = read_wav(path)?;
    let load_ms = ms(t);
    apply_gain(&mut mono, s.mic_gain_db); // the microphone boost, as the capture applies it
    let t = Instant::now();
    let captured = Captured::from_device(&mono, rate);
    let resample_ms = ms(t);

    let bus = Arc::new(EventBus::default());
    let engine = Engine::new(bus.clone(), dir.join("logs"));
    let registry = Registry::new(modules::all());
    registry.start(context(&settings, &bus, &dir));
    let paths = engine.paths(&s);
    let t = Instant::now();
    let started = engine.ensure_running(&s);
    let engine_start_ms = ms(t);
    let port = started?;
    if kill_engine {
        engine.kill_child_for_test();
    }
    let restarts = AtomicU32::new(0);
    let count = || {
        restarts.fetch_add(1, Ordering::Relaxed);
    };
    let t = Instant::now();
    let prompt = registry.engine_prompt();
    let first = engine.transcribe_with(&s, &captured.samples, prompt.as_deref(), &count);
    let restarts = restarts.into_inner();
    let transcribe_ms = ms(t);
    let t = Instant::now();
    let second = engine.transcribe_with(&s, &captured.samples, prompt.as_deref(), &|| {});
    let transcribe_warm_ms = ms(t);
    // While the engine runs: its video memory counts as the app's.
    let system = platform::system_stats();
    engine.stop();
    let transcript = first?;
    let deterministic = second.as_ref().map(|t| t.text.as_str()) == Ok(transcript.text.as_str());

    // The app's state machine: a key held for the length of the WAV.
    let kind = StageKind::of(&*registry);
    let mut machine = Machine::default();
    let mut inputs = VecDeque::from([
        Input::PttDown(0),
        Input::PttUp(captured.duration_ms()),
        Input::Captured(captured.clone()),
    ]);
    let (mut stages_ms, mut done) = (0.0, None::<Dictation>);
    while let Some(input) = inputs.pop_front() {
        for action in machine.on(input, kind) {
            match action {
                Action::Transcribe(_) => {
                    inputs.extend((0..restarts).map(|_| Input::EngineRestarted));
                    inputs.push_back(Input::Transcribed(Ok(transcript.clone())))
                }
                Action::Refine(text) => {
                    let t = Instant::now();
                    let (text, traces) = registry.run_traced(&text);
                    stages_ms = ms(t);
                    inputs.push_back(Input::Refined(text, traces));
                }
                Action::Paste(_) => inputs.push_back(Input::Pasted(Ok(
                    crate::core::paste::Delivery::Pasted(None),
                ))),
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
    let free = free.then(|| free_and_again(&engine, &registry, &bus, &captured, &s));
    let flushed = registry.flush(FLUSH);
    let (tech, modules) = (registry.tech_info(), registry.infos());
    registry.shutdown_all();
    let stages_state = match kind {
        StageKind::Silent => "silent (no Refining)",
        StageKind::None => "none",
        StageKind::Visible => "Refining",
    };
    Ok(json!({
        "ok": d.outcome == "pasted" && d.text.as_deref().is_some_and(|t| !t.is_empty())
            && free.as_ref().is_none_or(|f| f["ok"] == true),
        "free": free,
        "file": path,
        "audio": { "rate": rate, "channels": channels, "duration_ms": captured.duration_ms(), "peak_rms": captured.peak_rms, "voiced_ms": captured.voiced_ms },
        "raw": d.raw, "text": d.text, "language": d.language, "prompt": prompt,
        "dropped": (d.outcome == "dropped").then_some(&d.reason),
        "deterministic": deterministic, "stages": d.stages, "stages_state": stages_state,
        "dictation": d, "modules_flushed": flushed, "engine_killed": kill_engine,
        "ms": { "load_wav": load_ms, "resample": resample_ms, "engine_start": engine_start_ms,
            "transcribe_first": transcribe_ms, "transcribe_warm": transcribe_warm_ms,
            "stages": stages_ms, "total": ms(total) },
        "engine": { "exe": paths.exe, "model": paths.model, "port": port, "info": engine.info(&s) },
        "modules": modules, "tech": tech, "system": system,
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
    logging::init(&dir.join("logs"));
    if !modules::all().iter().any(|m| m.name() == "vad") {
        return Err("this build has no hands-free module (vad)".into());
    }
    // The user's settings, with mic mode A and hands-free on, in memory only.
    let mut s = user_settings(&dir);
    s.mic_mode = MicMode::AlwaysOpen;
    enable(&mut s, "vad", true);
    let settings = Arc::new(SettingsStore::in_memory(s.clone()));

    let (mono, rate, _) = read_wav(path)?;
    let pad = vec![0.0f32; rate as usize * 2];
    let fed = [&pad[..], &mono, &pad].concat();
    let audio_ms = fed.len() as u64 * 1000 / rate as u64;

    let bus = Arc::new(EventBus::default());
    let engine = Engine::new(bus.clone(), dir.join("logs"));
    let config = AudioConfig {
        mode: MicMode::AlwaysOpen,
        device: None,
        preroll_ms: s.preroll_ms,
    };
    let (capture, done) = Capture::spawn_fed(config, fed, rate);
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
            sink.locked().push(text.to_string());
            Ok(crate::core::paste::Delivery::Pasted(None))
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
        let mut s = log.locked();
        match e {
            Event::StateChanged { state } => {
                s.takes += usize::from(*state == PipelineState::Recording);
                s.states.push(*state);
            }
            Event::TextReady { text, .. } => s.texts.push(text.clone()),
            Event::Dropped { reason } => s.dropped.push(reason.clone()),
            Event::Error { stage, message } => s.errors.push(format!("{stage}: {message}")),
            Event::DictationDone(d) => s.dictations.push((**d).clone()),
            _ => {}
        }
    });
    registry.start(context(&settings, &bus, &dir));
    // Load the model before the speech starts, as a warm app would have it.
    let t = Instant::now();
    engine.ensure_running(&s)?;
    let engine_start_ms = ms(t);

    let _ = done.recv_timeout(Duration::from_millis(audio_ms + 10_000));
    // Then wait until the pipeline has been idle for a second (max 60 s).
    let until = Instant::now() + Duration::from_secs(60);
    let mut idle_since = Instant::now();
    while Instant::now() < until && idle_since.elapsed() <= Duration::from_secs(1) {
        if pipeline.state() != PipelineState::Idle {
            idle_since = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let flushed = registry.flush(FLUSH);
    let modules = registry.infos();
    registry.shutdown_all();
    engine.stop();

    let seen = seen.locked();
    let pasted = pasted.locked().clone();
    let first = pasted.first().map(|t| t.to_lowercase()).unwrap_or_default();
    let starts_complete = first.starts_with("and so");
    Ok(json!({
        "ok": seen.takes == 1 && pasted.len() == 1 && starts_complete && seen.errors.is_empty(),
        "file": path, "fed_ms": audio_ms, "silence_around_ms": 2000,
        "takes": seen.takes, "pasted": pasted, "texts": seen.texts, "dropped": seen.dropped,
        "errors": seen.errors, "first_words_kept": starts_complete, "states": seen.states,
        "dictations": seen.dictations, "stats": pipeline.stats(), "modules_flushed": flushed,
        "ms": { "engine_start": engine_start_ms, "total": ms(total) },
        "modules": modules,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selftest_reads_the_settings_but_writes_nothing_and_keeps_history_off() {
        let dir = std::env::temp_dir().join(format!("tfl-selftest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        let text = r#"{"mic_gain_db": 3, "modules": {"history": {"enabled": true}}}"#;
        std::fs::write(&file, text).unwrap();
        let s = user_settings(&dir);
        assert_eq!(s.mic_gain_db, 3, "the user's settings are used");
        assert_eq!(s.modules["history"]["enabled"], false);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            text,
            "file untouched"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
