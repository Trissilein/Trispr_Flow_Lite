//! Refinement: optional text stage through a `llama-server` child process.
//! Default OFF. The registry runs `transform_text` under the deadline and
//! keeps the raw text on a miss, an error or an empty result; this module
//! adds the protective rules of `guard` (it never lets a translation, a
//! rewrite or a much shorter or longer text through) and keeps the model
//! loaded only while it is needed (see `server`).
//!
//! `module_call` methods: `status`, `test`.

mod config;
mod guard;
mod server;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use crate::core::pipeline::PipelineState;
use config::Config;
use serde_json::{json, Value};
use server::{RunState, Server};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const NAME: &str = "refinement";

/// Sample for the "Try with sample text" button: fillers and a self-correction.
const SAMPLE: &str = "Also ähm ich wollte kurz sagen, dass wir das Update, ähm, nächste Woche, nein warte, übernächste Woche veröffentlichen. Und das Meeting dazu, äh, verschieben wir auf Donnerstag.";

/// The Module trait gives `text_stage` no context, so the deadline lives here.
static DEADLINE_MS: AtomicU64 = AtomicU64::new(2500);

fn server() -> &'static Server {
    static S: OnceLock<Server> = OnceLock::new();
    S.get_or_init(Server::default)
}

fn config(ctx: &ModuleContext) -> Config {
    ctx.settings.get().module_config(NAME)
}

fn refresh_deadline(cfg: &Config) {
    DEADLINE_MS.store(cfg.deadline_ms(), Ordering::Relaxed);
}

pub struct Refinement;

/// "build 12569" from `llama-server --version` (about 70 ms), cached per exe;
/// "unknown" when it does not say.
fn llama_build(exe: &std::path::Path) -> String {
    static CACHE: std::sync::Mutex<Option<(std::path::PathBuf, String)>> =
        std::sync::Mutex::new(None);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, b)) = c.as_ref().filter(|(p, _)| p == exe) {
        return b.clone();
    }
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--version");
    crate::core::platform::hide_console(&mut cmd);
    let out = cmd.output().map(|o| {
        let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
        s.push_str(&String::from_utf8_lossy(&o.stderr));
        s
    });
    let build = out
        .ok()
        .and_then(|s| {
            let i = s.find("build ")?;
            let n: String = s[i + 6..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            (!n.is_empty()).then(|| format!("build {n}"))
        })
        .unwrap_or_else(|| "unknown".into());
    *c = Some((exe.to_path_buf(), build.clone()));
    build
}

/// What came back from the model and what the rules made of it.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// Too short or too long to send; the input stays.
    Skipped,
    Accepted(String),
    Rejected {
        output: String,
        reason: &'static str,
    },
}

/// Refine `text`. `until` bounds the wait for the server and for the answer.
fn run(ctx: &ModuleContext, cfg: &Config, text: &str, until: Instant) -> Result<Outcome, String> {
    let text = text.trim();
    if guard::word_count(text) < guard::MIN_WORDS || text.chars().count() > guard::MAX_INPUT_CHARS {
        return Ok(Outcome::Skipped);
    }
    let srv = server();
    let conn = srv.ensure_running(ctx, cfg)?;
    let left = until
        .checked_duration_since(Instant::now())
        .filter(|d| *d >= Duration::from_millis(100))
        .ok_or("runtime start used up the deadline")?;
    let answer = srv.request(
        &conn,
        cfg.system_prompt(),
        text,
        config::max_tokens(text),
        left,
    )?;
    let output = guard::tidy(&answer);
    Ok(match guard::check(text, &output) {
        Ok(()) => Outcome::Accepted(output),
        Err(reason) => Outcome::Rejected { output, reason },
    })
}

impl Module for Refinement {
    fn name(&self) -> &'static str {
        NAME
    }

    fn default_enabled(&self) -> bool {
        false
    }

    fn init(&self, ctx: &ModuleContext) -> Result<(), String> {
        let cfg = config(ctx);
        refresh_deadline(&cfg);
        // Missing runtime or model: say it now, once, instead of at the first dictation.
        #[cfg(test)]
        if server::tests::override_conn().is_some() {
            return Ok(());
        }
        let paths = config::resolve_paths(&cfg);
        match config::check_paths(&paths) {
            Err(e) => ctx.bus.publish(Event::Error {
                stage: NAME.into(),
                message: e,
            }),
            // Dev and self-test switch: block until the model is loaded, so the first
            // text already meets the deadline. Normal runs load on the first key press.
            Ok(()) if std::env::var_os("TFL_REFINE_WAIT").is_some() => {
                if let Err(e) = server().ensure_running(ctx, &cfg) {
                    log::warn!("refinement: {e}");
                }
            }
            Ok(()) => {}
        }
        Ok(())
    }

    fn on_event(&self, ctx: &ModuleContext, event: &Event) {
        match event {
            // Load the model while the user is still speaking.
            Event::StateChanged {
                state: PipelineState::Recording,
            } if server().state() == RunState::Stopped => {
                let (ctx, cfg) = (ctx.clone(), config(ctx));
                if config::check_paths(&config::resolve_paths(&cfg)).is_ok() {
                    std::thread::spawn(move || {
                        if let Err(e) = server().ensure_running(&ctx, &cfg) {
                            log::warn!("refinement: warm-up failed: {e}");
                        }
                    });
                }
            }
            Event::SettingsChanged => refresh_deadline(&config(ctx)),
            _ => {}
        }
    }

    fn text_stage(&self) -> Option<Duration> {
        Some(Duration::from_millis(DEADLINE_MS.load(Ordering::Relaxed)))
    }

    fn transform_text(&self, ctx: &ModuleContext, text: &str) -> Result<String, String> {
        let cfg = config(ctx);
        let until = Instant::now() + Duration::from_millis(cfg.deadline_ms());
        match run(ctx, &cfg, text, until)? {
            Outcome::Skipped => Err(super::skipped("text too short or too long")),
            Outcome::Accepted(out) => Ok(out),
            Outcome::Rejected { reason, .. } => Err(super::rejected(reason)),
        }
    }

    /// llama.cpp build (from `llama-server --version`, once per exe) and model.
    fn info(&self, ctx: &ModuleContext) -> Vec<(String, String)> {
        let p = config::resolve_paths(&config(ctx));
        let build = p.exe.is_file().then(|| llama_build(&p.exe));
        vec![
            (
                "Runtime".into(),
                build.map_or("not installed".into(), |b| format!("llama.cpp {b}")),
            ),
            (
                "Model".into(),
                self.model(ctx).unwrap_or_else(|| "none".into()),
            ),
        ]
    }

    fn model(&self, ctx: &ModuleContext) -> Option<String> {
        let p = config::resolve_paths(&config(ctx)).model;
        p.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    fn command(&self, ctx: &ModuleContext, method: &str, args: Value) -> Result<Value, String> {
        let cfg = config(ctx);
        match method {
            "status" => {
                let paths = config::resolve_paths(&cfg);
                let error = config::check_paths(&paths)
                    .err()
                    .or_else(|| server().last_error());
                let state = match (&error, server().state()) {
                    (Some(_), _) => "error",
                    (None, RunState::Stopped) => "idle",
                    (None, RunState::Starting) => "starting",
                    (None, RunState::Running) => "running",
                };
                Ok(json!({
                    "state": state,
                    "error": error,
                    "model": paths.model.file_name().map(|n| n.to_string_lossy()),
                    "deadline_ms": cfg.deadline_ms(),
                }))
            }
            // Runs the real chain with a generous time limit, so a cold start
            // can finish. The reply says what the rules made of the answer.
            "test" => {
                let input = args
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or(SAMPLE);
                let t = Instant::now();
                let outcome = run(ctx, &cfg, input, t + Duration::from_secs(120))?;
                let ms = t.elapsed().as_millis() as u64;
                let (output, accepted, note) = match outcome {
                    Outcome::Skipped => (
                        input.to_string(),
                        false,
                        "Text too short or too long to refine.".to_string(),
                    ),
                    Outcome::Accepted(o) => (o, true, String::new()),
                    Outcome::Rejected { output, reason } => (
                        output,
                        false,
                        format!("Result would be discarded: {reason}."),
                    ),
                };
                Ok(
                    json!({ "input": input, "output": output, "accepted": accepted, "note": note, "ms": ms }),
                )
            }
            _ => Err(format!("{NAME}: unknown method '{method}'")),
        }
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        server().stop();
    }

    /// What this module would use, so the updater sees a runtime or model
    /// that is already here (env, settings or dev default) and downloads nothing.
    fn resolve_path(&self, ctx: &ModuleContext, key: &str) -> Option<std::path::PathBuf> {
        let p = config::resolve_paths(&config(ctx));
        match key {
            "modules.refinement.server_dir" if p.exe.is_file() => {
                p.exe.parent().map(|d| d.to_path_buf())
            }
            "modules.refinement.model_path" if p.model.is_file() => Some(p.model),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::server::tests::{fake_server, set_override, SERIAL};
    use super::*;
    use crate::core::events::EventBus;
    use crate::core::pipeline::TextStages;
    use crate::core::settings::{Settings, SettingsStore};
    use crate::modules::Registry;
    use std::sync::atomic::Ordering as O;
    use std::sync::Arc;

    const TEXT: &str =
        "Also ich wollte kurz sagen dass wir das Update nächste Woche veröffentlichen";

    fn ctx(extra: Value) -> ModuleContext {
        let mut s = Settings::default();
        let mut m = json!({"enabled": true});
        m.as_object_mut()
            .unwrap()
            .extend(extra.as_object().cloned().unwrap_or_default());
        s.modules.insert(NAME.into(), m);
        ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(s)),
            bus: Arc::new(EventBus::default()),
            data_dir: std::env::temp_dir(),
        }
    }

    fn registry(ctx: &ModuleContext) -> Arc<Registry> {
        let r = Registry::new(vec![Arc::new(Refinement)]);
        r.start(ctx.clone());
        r
    }

    #[test]
    fn default_is_off_with_a_deadline() {
        assert!(!Refinement.default_enabled());
        assert!(Refinement.text_stage().is_some());
    }

    #[test]
    fn accepted_rejected_and_skipped() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let c = ctx(json!({}));
        let cfg = config(&c);
        let until = || Instant::now() + Duration::from_secs(3);

        let (conn, hits) = fake_server(
            Duration::ZERO,
            " Ich wollte kurz sagen, dass wir das Update nächste Woche veröffentlichen.\n",
        );
        set_override(Some(conn));
        assert_eq!(
            run(&c, &cfg, TEXT, until()).unwrap(),
            Outcome::Accepted(
                "Ich wollte kurz sagen, dass wir das Update nächste Woche veröffentlichen.".into()
            )
        );
        assert_eq!(hits.load(O::SeqCst), 1);

        // Too short: the model is not asked at all.
        assert_eq!(
            run(&c, &cfg, "Okay, mach das.", until()).unwrap(),
            Outcome::Skipped
        );
        assert_eq!(hits.load(O::SeqCst), 1);

        // The model translates: the rules discard it.
        let (conn, _) = fake_server(
            Duration::ZERO,
            "I wanted to say briefly that we are releasing the update next week",
        );
        set_override(Some(conn));
        assert!(matches!(
            run(&c, &cfg, TEXT, until()).unwrap(),
            Outcome::Rejected { .. }
        ));
        set_override(None);
    }

    #[test]
    fn registry_pastes_raw_when_the_model_is_too_slow() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let c = ctx(json!({"deadline_ms": 500}));
        let (conn, _) = fake_server(
            Duration::from_millis(1500),
            "Ich wollte kurz sagen, dass wir das Update nächste Woche veröffentlichen.",
        );
        set_override(Some(conn));
        let r = registry(&c);
        assert!(r.has_stage());
        let t = Instant::now();
        assert_eq!(r.run(TEXT), TEXT, "raw text on a missed deadline");
        let took = t.elapsed();
        assert!(
            took >= Duration::from_millis(450) && took < Duration::from_millis(1200),
            "{took:?}"
        );
        set_override(None);
    }

    #[test]
    fn registry_uses_the_refined_text_in_time_and_keeps_raw_otherwise() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let c = ctx(json!({}));
        let r = registry(&c);
        let (conn, _) = fake_server(
            Duration::from_millis(50),
            "Ich wollte kurz sagen, dass wir das Update nächste Woche veröffentlichen.",
        );
        set_override(Some(conn));
        assert_eq!(
            r.run(TEXT),
            "Ich wollte kurz sagen, dass wir das Update nächste Woche veröffentlichen."
        );
        let (conn, _) = fake_server(Duration::ZERO, "");
        set_override(Some(conn));
        assert_eq!(r.run(TEXT), TEXT, "empty result keeps the text");
        let (conn, _) = fake_server(
            Duration::ZERO,
            "Wir sollten das später noch einmal ganz anders erklären und ausführlich begründen",
        );
        set_override(Some(conn));
        assert_eq!(r.run(TEXT), TEXT, "unrelated result keeps the text");
        set_override(None);
    }

    #[test]
    fn missing_runtime_gives_a_clear_error_and_one_event() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        if std::env::var_os("TFL_REFINE_DIR").is_some() {
            return;
        }
        let c = ctx(json!({"server_dir": r"Z:\nope"}));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = seen.clone();
        c.bus.subscribe(move |e| {
            if let Event::Error { stage, message } = e {
                s2.lock().unwrap().push((stage.clone(), message.clone()));
            }
        });
        let e = run(
            &c,
            &config(&c),
            TEXT,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(e.starts_with("Refinement runtime not found at Z:"), "{e}");
        let _ = run(
            &c,
            &config(&c),
            TEXT,
            Instant::now() + Duration::from_secs(1),
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "same message is published once: {seen:?}");
        assert_eq!(seen[0].0, "refinement");
        // status says the same, without starting anything
        let st = Refinement.command(&c, "status", Value::Null).unwrap();
        assert_eq!(st["state"], "error");
    }

    #[test]
    fn test_call_reports_output_and_verdict() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let c = ctx(json!({}));
        let (conn, _) = fake_server(Duration::ZERO, "Ich wollte kurz sagen, dass wir das Update übernächste Woche veröffentlichen. Und das Meeting dazu verschieben wir auf Donnerstag.");
        set_override(Some(conn));
        let v = Refinement.command(&c, "test", Value::Null).unwrap();
        assert_eq!(v["accepted"], true, "{v}");
        assert!(v["output"].as_str().unwrap().contains("übernächste"));
        assert!(Refinement.command(&c, "nope", Value::Null).is_err());
        set_override(None);
    }

    /// Real server, real model: the eight reference texts of M10 through the
    /// module. Prints input, answer, verdict and time per text.
    /// `cargo test --release refinement::tests::reference_texts -- --ignored --nocapture`
    /// Env: `TFL_REFINE_PRESET` (`minimal` or `copy_words`), `TFL_REFINE_DIR`, `TFL_REFINE_MODEL`.
    #[test]
    #[ignore = "needs llama-server and the model; run by hand"]
    fn reference_texts_with_the_real_model() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let preset = std::env::var("TFL_REFINE_PRESET").unwrap_or_else(|_| "minimal".into());
        let c = ctx(json!({ "preset": preset }));
        let cfg = config(&c);
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tools/measure/dictations/ref/"
        );
        let t = Instant::now();
        server().ensure_running(&c, &cfg).expect("server start");
        println!(
            "preset={preset} server ready after {} ms",
            t.elapsed().as_millis()
        );
        for n in 1..=8 {
            let input = std::fs::read_to_string(format!("{dir}0{n}.txt")).unwrap();
            let t = Instant::now();
            let r = run(&c, &cfg, &input, t + Duration::from_secs(60));
            let ms = t.elapsed().as_millis();
            println!("--- 0{n}: {ms} ms (deadline {} ms)", cfg.deadline_ms());
            match r {
                Ok(Outcome::Accepted(o)) => println!("ACCEPTED: {o}"),
                Ok(Outcome::Rejected { output, reason }) => {
                    println!(
                        "REJECTED ({reason}), model said: {output}\nFINAL (raw kept): {}",
                        input.trim()
                    )
                }
                Ok(Outcome::Skipped) => println!("SKIPPED"),
                Err(e) => println!("ERROR: {e}"),
            }
        }
        server().stop();
    }

    #[test]
    fn warm_up_on_recording_only_when_stopped_and_possible() {
        // No runtime on this path: the event must not panic or spawn a start.
        let c = ctx(json!({"server_dir": r"Z:\nope"}));
        Refinement.on_event(
            &c,
            &Event::StateChanged {
                state: PipelineState::Recording,
            },
        );
        assert_eq!(server().state(), RunState::Stopped);
    }
}
