//! Refinement: optional text stage through a `llama-server` child process.
//! Default OFF. The registry runs `transform_text` under the deadline and
//! keeps the raw text on a miss, an error or an empty result; this module
//! adds the protective rules of `guard` (it never lets a translation, a
//! rewrite or a much shorter or longer text through) and keeps the model
//! loaded only while it is needed (see `server`).
//!
//! Which prompt runs is a preset (see `presets`): clean ones keep the sense of
//! what was said and are checked against it, rewrite ones (summary, task list)
//! only against nonsense. The user's own presets (and the ones an older
//! version imported from the old Trispr Flow) are in `modules.refinement.presets`.
//!
//! `module_call` methods: `status`, `state`, `test`, `select`, `create`,
//! `duplicate`, `update`, `delete`.

mod ahead;
mod config;
mod guard;
mod presets;
mod server;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use crate::core::paths::{check_file, check_folder, PathInUse, Source};
use crate::core::pipeline::PipelineState;
use crate::core::Lock;
use config::Config;
use presets::Kind;
use serde_json::{json, Value};
use server::{RunState, Server};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const NAME: &str = "refinement";
/// What this module answers to `resolve_path`, and what the updater answers back.
const KEY_SERVER_DIR: &str = "modules.refinement.server_dir";
const KEY_MODEL: &str = "modules.refinement.model_path";

/// Sample for the "Try with sample text" button: fillers and a self-correction.
const SAMPLE: &str = "Also ähm ich wollte kurz sagen, dass wir das Update, ähm, nächste Woche, nein warte, übernächste Woche veröffentlichen. Und das Meeting dazu, äh, verschieben wir auf Donnerstag.";

/// The Module trait gives `text_stage` no context, so the deadline lives here.
static DEADLINE_MS: AtomicU64 = AtomicU64::new(2500);

fn server() -> &'static Server {
    static S: OnceLock<Server> = OnceLock::new();
    S.get_or_init(Server::default)
}

fn config(ctx: &ModuleContext) -> Config {
    let mut cfg: Config = ctx.settings.get().module_config(NAME);
    presets::sanitize(&mut cfg.presets);
    cfg
}

/// Runtime and model: env, the user's setting, what the updater installed
/// (asked every time, so a download or a cleared field counts at once and
/// nothing is written into the settings), the development default.
fn paths_with(cfg: &Config, ask: &dyn Fn(&str) -> Option<PathBuf>) -> config::Paths {
    sources_with(cfg, ask).0
}

/// `paths_with` and where the runtime and the model come from.
fn sources_with(
    cfg: &Config,
    ask: &dyn Fn(&str) -> Option<PathBuf>,
) -> (config::Paths, Source, Source) {
    let (mut p, mut exe_src, mut model_src) = config::resolve_sources(cfg);
    if !p.exe.is_file() {
        if let Some(d) = ask(KEY_SERVER_DIR) {
            (p.exe, exe_src) = (d.join("llama-server.exe"), Source::Provided);
        }
    }
    if !p.model.is_file() {
        if let Some(m) = ask(KEY_MODEL) {
            (p.model, model_src) = (m, Source::Provided);
        }
    }
    (p, exe_src, model_src)
}

fn paths(ctx: &ModuleContext, cfg: &Config) -> config::Paths {
    paths_with(cfg, &|k| ctx.resolve_path(k))
}

/// The deadline of the active preset: a rewrite writes more, so it may wait longer.
fn refresh_deadline(cfg: &Config) {
    DEADLINE_MS.store(cfg.active_deadline_ms(), Ordering::Relaxed);
}

/// Change the presets and the choice under the settings write lock, so the
/// settings window and a take never lose each other's change. Not for `init`:
/// `update_settings` holds the lock while it starts modules.
fn edit<T>(
    ctx: &ModuleContext,
    f: impl FnOnce(&mut Config) -> Result<T, String>,
) -> Result<T, String> {
    let out = ctx.settings.edit_module(NAME, |_| {
        let mut cfg = config(ctx);
        let out = f(&mut cfg)?;
        let patch = json!({ "preset": cfg.preset, "presets": cfg.presets });
        Ok((out, patch))
    })?;
    refresh_deadline(&config(ctx));
    ctx.bus.publish(Event::SettingsChanged);
    Ok(out)
}

/// One short English sentence for the stage trace (shown in the history): no
/// text of the user, no paths. The full error goes to the log.
fn failure_reason(e: &str) -> &'static str {
    #[rustfmt::skip]
    const REASONS: [(&str, &str); 9] = [
        ("Refinement is not set up yet (runtime", "refinement runtime not installed"),
        ("Refinement is not set up yet (model", "refinement model file not found"),
        ("Refinement runtime could not start", "refinement runtime could not start"),
        ("Refinement runtime stopped", "refinement runtime stopped during start"),
        ("Refinement runtime did not answer", "refinement runtime did not start in time"),
        ("runtime start used up", "model start used up the time limit"),
        ("refinement request timed out", "model did not answer in time"),
        ("refinement request failed", "model server not reachable"),
        ("refinement HTTP", "model server returned an error"),
    ];
    REASONS
        .iter()
        .find(|(prefix, _)| e.starts_with(prefix))
        .map_or("refinement failed", |r| r.1)
}

pub struct Refinement;

/// "build 12569" from `llama-server --version` (about 70 ms), cached per exe;
/// "unknown" when it does not say.
fn llama_build(exe: &Path) -> String {
    static CACHE: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);
    let mut c = CACHE.locked();
    if let Some((_, b)) = c.as_ref().filter(|(p, _)| p == exe) {
        return b.clone();
    }
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--version");
    crate::core::platform::hide_console(&mut cmd);
    let build = cmd
        .output()
        .ok()
        .and_then(|o| {
            let s = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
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
#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    /// Too short or too long to send; the input stays.
    Skipped(&'static str),
    Accepted(String),
    Rejected {
        output: String,
        reason: &'static str,
    },
}

/// Refine `text`. `until` bounds the wait for the server and for the answer.
fn run(ctx: &ModuleContext, cfg: &Config, text: &str, until: Instant) -> Result<Outcome, String> {
    let preset = cfg.active();
    let text = text.trim();
    if guard::word_count(text) < guard::min_words(preset.kind) {
        return Ok(Outcome::Skipped("text too short to refine"));
    }
    if text.chars().count() > guard::MAX_INPUT_CHARS {
        return Ok(Outcome::Skipped("text too long to refine"));
    }
    let srv = server();
    let conn = srv.ensure_running(ctx, cfg)?;
    let left = until
        .checked_duration_since(Instant::now())
        .filter(|d| *d >= Duration::from_millis(100))
        .ok_or("runtime start used up the deadline")?;
    let max = config::max_tokens(text, preset.kind);
    let answer = srv.request(&conn, &preset.prompt, text, max, left)?;
    let output = guard::tidy(&answer);
    Ok(match guard::check_for(preset.kind, text, &output) {
        Ok(()) => Outcome::Accepted(output),
        Err(reason) => Outcome::Rejected { output, reason },
    })
}

/// The preset and its kind, e.g. "Summary (rewrite)".
fn label(p: &presets::Preset) -> String {
    let kind = format!("{:?}", p.kind).to_lowercase();
    format!("{} ({kind})", p.name)
}

/// The optional `kind` argument; `None` when absent or null.
fn kind_arg(args: &Value) -> Result<Option<Kind>, &'static str> {
    match args.get("kind") {
        None | Some(Value::Null) => Ok(None),
        Some(k) => serde_json::from_value(k.clone())
            .map(Some)
            .map_err(|_| "The kind is 'clean' or 'rewrite'."),
    }
}

/// Runtime state for the section's status line.
fn status(ctx: &ModuleContext, cfg: &Config) -> Value {
    let paths = paths(ctx, cfg);
    let error = config::check_paths(&paths)
        .err()
        .or_else(|| server().last_error());
    let state = match (&error, server().state()) {
        (Some(_), _) => "error",
        (None, RunState::Stopped) => "idle",
        (None, RunState::Starting) => "starting",
        (None, RunState::Running) => "running",
    };
    json!({ "state": state, "error": error })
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
        match config::check_paths(&paths(ctx, &cfg)) {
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
        // What was prepared belongs to one take only.
        if let Event::StateChanged { state } = event {
            ahead::on_state(*state);
        }
        match event {
            // Load the model while the user is still speaking.
            Event::StateChanged {
                state: PipelineState::Recording,
            } if server().state() == RunState::Stopped => {
                let (ctx, cfg) = (ctx.clone(), config(ctx));
                if config::check_paths(&paths(&ctx, &cfg)).is_ok() {
                    std::thread::spawn(move || {
                        if let Err(e) = server().ensure_running(&ctx, &cfg) {
                            log::warn!("refinement: warm-up failed: {e}");
                        }
                    });
                }
            }
            Event::SettingsChanged => {
                let cfg = config(ctx);
                refresh_deadline(&cfg);
                server().stop_if_moved(&paths(ctx, &cfg));
                // A running runtime follows a changed idle time at once.
                server().set_idle_timeout(ctx.settings.get().engine_idle_timeout_s);
            }
            _ => {}
        }
    }

    fn text_stage(&self) -> Option<Duration> {
        Some(Duration::from_millis(DEADLINE_MS.load(Ordering::Relaxed)))
    }

    fn stage_deadline(&self, base: Duration, text: &str) -> Duration {
        config::deadline_for(base, text)
    }

    fn prepare(&self, ctx: &ModuleContext, text: &str) {
        ahead::prepare(ctx, config(ctx), text);
    }

    fn transform_text(&self, ctx: &ModuleContext, text: &str) -> Result<String, String> {
        let cfg = config(ctx);
        let base = Duration::from_millis(cfg.active_deadline_ms());
        let until = Instant::now() + config::deadline_for(base, text);
        let started = Instant::now();
        let (result, ready, asked) = if ahead::prepared(&cfg) {
            // Early enough to hand over what is done, a server being stopped included (550 ms).
            ahead::refine(ctx, &cfg, text, until - Duration::from_millis(800))
        } else {
            (run(ctx, &cfg, text, until), 0, 1)
        };
        log::info!(
            "refinement: {ready} blocks prepared, {asked} asked after release, {} kept as spoken, {} ms",
            ahead::kept(),
            started.elapsed().as_millis()
        );
        let outcome = match result {
            Ok(Outcome::Skipped(why)) => Err(super::skipped(why)),
            Ok(Outcome::Accepted(out)) => Ok(out),
            Ok(Outcome::Rejected { reason, output }) => Err(super::rejected_with(reason, &output)),
            Err(e) => {
                log::warn!("refinement: {e}");
                Err(failure_reason(&e).into())
            }
        };
        ahead::on_state(PipelineState::Idle);
        outcome
    }

    /// llama.cpp build (from `llama-server --version`, once per exe), model and preset.
    fn info(&self, ctx: &ModuleContext) -> Vec<(String, String)> {
        let cfg = config(ctx);
        let p = paths(ctx, &cfg);
        let build = p.exe.is_file().then(|| llama_build(&p.exe));
        // Reserved label: the engine section shows it as the run state.
        let state = match server().state() {
            RunState::Running => "running",
            RunState::Starting => "starting",
            RunState::Stopped => "stopped",
        };
        let runtime = build.map_or("not installed".into(), |b| format!("llama.cpp {b}"));
        let model = self.model(ctx).unwrap_or_else(|| "none".into());
        vec![
            (super::INFO_STATE.into(), state.into()),
            ("Runtime".into(), runtime),
            ("Model".into(), model),
            ("Preset".into(), label(&cfg.active())),
        ]
    }

    fn paths(&self, ctx: &ModuleContext) -> Vec<PathInUse> {
        let (p, exe_src, model_src) = sources_with(&config(ctx), &|k| ctx.resolve_path(k));
        let dir = p.exe.parent().unwrap_or(Path::new(""));
        vec![
            PathInUse::new("Refinement runtime", dir, exe_src, p.exe.is_file()),
            PathInUse::new("Refinement model", &p.model, model_src, p.model.is_file()),
        ]
    }

    /// The active preset and its kind, e.g. "Summary (rewrite)".
    fn stage_detail(&self, ctx: &ModuleContext) -> Option<String> {
        let preset = label(&config(ctx).active());
        Some(match ahead::kept() {
            0 => preset,
            n => format!("{preset}, blocks kept as spoken: {n}"),
        })
    }

    fn model(&self, ctx: &ModuleContext) -> Option<String> {
        let p = paths(ctx, &config(ctx)).model;
        p.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    fn command(&self, ctx: &ModuleContext, method: &str, args: Value) -> Result<Value, String> {
        let cfg = config(ctx);
        let text = |key: &str| args.get(key).and_then(Value::as_str);
        let id = || text("id").ok_or_else(|| format!("{NAME}: 'id' missing"));
        match method {
            "status" => Ok(status(ctx, &cfg)),
            // Everything the section shows, in one call.
            "state" => {
                let list: Vec<Value> = presets::all(&cfg.presets)
                    .into_iter()
                    .map(|p| {
                        let hint = presets::builtin(&p.id).map(|b| b.hint);
                        json!({ "id": p.id, "name": p.name, "prompt": p.prompt, "kind": p.kind,
                                "origin": p.origin, "hint": hint })
                    })
                    .collect();
                Ok(json!({
                    "presets": list,
                    "active": cfg.active().id,
                    "server_dir": cfg.server_dir,
                    "model_path": cfg.model_path,
                    "status": status(ctx, &cfg),
                }))
            }
            "select" => {
                let id = id()?;
                edit(ctx, |c| {
                    presets::find(&c.presets, id).ok_or("This preset is gone.")?;
                    c.preset = id.into();
                    Ok(Value::Null)
                })
            }
            // A new own preset, made active; blanks take a name and the Minimal prompt.
            "create" => {
                let kind = kind_arg(&args)?.unwrap_or(Kind::Clean);
                let blank = |k: &str, d: &'static str| {
                    text(k)
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .unwrap_or(d)
                };
                edit(ctx, |c| {
                    let name = presets::free_name(&c.presets, blank("name", "New preset"));
                    let prompt = blank("prompt", presets::PROMPT_MINIMAL);
                    let new = presets::add(&mut c.presets, &name, prompt, kind)?;
                    c.preset = new.clone();
                    Ok(json!({ "id": new }))
                })
            }
            // A copy of any preset (built-in too) as the user's own, made active.
            "duplicate" => {
                let id = id()?;
                edit(ctx, |c| {
                    let from = presets::find(&c.presets, id).ok_or("This preset is gone.")?;
                    let name: String = format!("{} (copy)", from.name)
                        .chars()
                        .take(presets::MAX_NAME_CHARS)
                        .collect();
                    let name = presets::free_name(&c.presets, &name);
                    let new = presets::add(&mut c.presets, &name, &from.prompt, from.kind)?;
                    c.preset = new.clone();
                    Ok(json!({ "id": new }))
                })
            }
            "update" => {
                let id = id()?;
                let kind = kind_arg(&args)?;
                edit(ctx, |c| {
                    presets::update(&mut c.presets, id, text("name"), text("prompt"), kind)?;
                    Ok(Value::Null)
                })
            }
            "delete" => {
                let id = id()?;
                edit(ctx, |c| {
                    presets::remove(&mut c.presets, id)?;
                    if c.preset == id {
                        c.preset = presets::DEFAULT_ID.into();
                    }
                    Ok(Value::Null)
                })
            }
            // Runs the real chain with a generous time limit, so a cold start
            // can finish. The reply says what the rules made of the answer.
            "test" => {
                let input = text("text")
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or(SAMPLE);
                let preset = cfg.active();
                let t = Instant::now();
                let outcome = run(ctx, &cfg, input, t + Duration::from_secs(120))?;
                let ms = t.elapsed().as_millis() as u64;
                let (output, accepted, note) = match outcome {
                    Outcome::Skipped(why) => (
                        input.to_string(),
                        false,
                        format!("Not sent to the model: {why}."),
                    ),
                    Outcome::Accepted(o) => (o, true, String::new()),
                    Outcome::Rejected { output, reason } => (
                        output,
                        false,
                        format!("Result would be discarded: {reason}."),
                    ),
                };
                Ok(
                    json!({ "input": input, "output": output, "accepted": accepted,
                           "note": note, "ms": ms, "preset": preset.name, "kind": preset.kind }),
                )
            }
            _ => Err(format!("{NAME}: unknown method '{method}'")),
        }
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        ahead::on_state(PipelineState::Idle);
        server().stop();
    }

    /// The next take starts the runtime again (warm-up at `Recording`).
    fn free_memory(&self, _ctx: &ModuleContext) {
        server().stop();
    }

    /// What this module would use, so the updater sees a runtime or model
    /// that is already here (env, settings or dev default) and downloads nothing.
    /// A changed runtime folder must hold `llama-server.exe`, a changed model must be a `.gguf`.
    fn check_settings(&self, before: &Value, after: &Value) -> Result<(), (String, String)> {
        let changed = |k: &str| {
            let v = |x: &Value| x[k].as_str().map(|s| s.trim().to_string());
            let new = v(after).filter(|s| !s.is_empty());
            (new != v(before).filter(|s| !s.is_empty()))
                .then_some(new)
                .flatten()
        };
        let field = |k: &str, r: Result<(), String>| r.map_err(|m| (k.to_string(), m));
        if let Some(d) = changed("server_dir") {
            field("server_dir", check_folder(&d, Some("llama-server.exe")))?;
        }
        if let Some(m) = changed("model_path") {
            field("model_path", check_file(&m, &["gguf"]))?;
        }
        Ok(())
    }

    fn resolve_path(&self, ctx: &ModuleContext, key: &str) -> Option<PathBuf> {
        // Own view only (env, setting, dev default): asking back would loop.
        let p = config::resolve_paths(&config(ctx));
        match key {
            KEY_SERVER_DIR if p.exe.is_file() => p.exe.parent().map(|d| d.to_path_buf()),
            KEY_MODEL if p.model.is_file() => Some(p.model),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::server::tests::{fake_server, last_body, set_override, SERIAL};
    use super::*;
    use crate::core::events::EventBus;
    use crate::core::pipeline::TextStages;
    use crate::core::settings::{Settings, SettingsStore};
    use crate::modules::Registry;
    use std::sync::atomic::Ordering as O;
    use std::sync::Arc;

    const TEXT: &str =
        "Also ich wollte kurz sagen dass wir das Update nächste Woche veröffentlichen";

    /// The presets in the settings of a user who has the old app's five
    /// (imported by an older version), with the flag that version set.
    fn imported_presets() -> Value {
        let lang = "Write the result in the same language as the transcript: a German transcript gives a German result, an English one an English result, and in a mixed transcript every part keeps its own language. Do not translate anything.";
        let mk = |id: &str, name: &str, prompt: String, kind: &str, origin: &str| json!({"id": id, "name": name, "prompt": prompt, "kind": kind, "origin": origin});
        json!([
            mk("wording", "Wording", format!("You are editing a speech-to-text transcript. Improve grammar, punctuation, capitalization, and wording clarity while preserving meaning and tone. Return only the final corrected transcript.\n\n{lang}"), "clean", "user"),
            mk("summary", "Summary", format!("Summarize this transcript into 3 to 6 concise bullet points. Preserve key facts, numbers, names, and decisions. Return only the bullet list.\n\n{lang}"), "rewrite", "user"),
            mk("action_items", "Action items", format!("Convert this transcript into actionable tasks. Use bullets. Return only the action list.\n\n{lang}"), "rewrite", "user"),
            mk("technical_specs", "Technical specs", format!("Rewrite this transcript in technical specification style. Return only the structured result.\n\n{lang}"), "rewrite", "user"),
            mk("llm_prompt", "LLM prompt", "You are an expert prompt engineer. Convert the following spoken dictation into a precise, high-quality prompt for a large language model.\n\nRules:\n- Always write the resulting prompt in English, regardless of the input language.".into(), "rewrite", "user"),
            mk("tf-team-mail", "Team mail", "Write a short mail to the team.".into(), "rewrite", "imported"),
        ])
    }

    fn ctx(extra: Value) -> ModuleContext {
        let mut s = Settings::default();
        let mut m = json!({"enabled": true, "legacy_seeded": true, "presets": imported_presets()});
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

    /// What an installer build sees: no dev default. The runtime and model
    /// the updater installed are found without any setting, a user's file
    /// wins, and a cleared or dead field falls back to the installed one at once.
    #[test]
    fn installed_runtime_and_model_are_found_without_settings() {
        let d = std::env::temp_dir().join(format!("tfl-paths-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (exe_dir, model) = (d.join("srv"), d.join("m.gguf"));
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::write(exe_dir.join("llama-server.exe"), b"x").unwrap();
        std::fs::write(&model, b"x").unwrap();
        let ask = |k: &str| match k {
            KEY_SERVER_DIR => Some(exe_dir.clone()),
            KEY_MODEL => Some(model.clone()),
            _ => None,
        };
        let none = |_: &str| None;
        let mut cfg = Config::default();
        let p = paths_with(&cfg, &ask);
        assert_eq!(
            (p.exe, p.model.clone()),
            (exe_dir.join("llama-server.exe"), model.clone())
        );
        assert!(
            config::check_paths(&paths_with(&cfg, &none)).is_err(),
            "nothing installed"
        );
        // The user's own file wins; a dead path in the field does not.
        let mine = d.join("mine.gguf");
        std::fs::write(&mine, b"x").unwrap();
        cfg.model_path = Some(mine.display().to_string());
        assert_eq!(paths_with(&cfg, &ask).model, mine);
        let (_, exe_src, model_src) = sources_with(&cfg, &ask);
        assert_eq!((exe_src, model_src), (Source::Provided, Source::Own));
        cfg.model_path = Some(d.join("gone.gguf").display().to_string());
        assert_eq!(paths_with(&cfg, &ask).model, model);
        assert_eq!(
            sources_with(&cfg, &ask).2,
            Source::Provided,
            "a dead own path falls through"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn default_is_off_with_a_deadline() {
        assert!(!Refinement.default_enabled());
        assert!(Refinement.text_stage().is_some());
    }

    #[test]
    fn accepted_rejected_and_skipped() {
        let _g = SERIAL.locked();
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
            Outcome::Skipped("text too short to refine")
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
        let _g = SERIAL.locked();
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
        let _g = SERIAL.locked();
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
        let _g = SERIAL.locked();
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
        assert!(
            e.starts_with("Refinement is not set up yet (runtime missing at Z:"),
            "{e}"
        );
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
        let _g = SERIAL.locked();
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
    /// Env: `TFL_REFINE_PRESET` (`minimal` or `copy_words`), `TFL_REFINE_DIR`, `TFL_REFINE_MODEL`,
    /// `TFL_REFINE_TEXTS` (a file with one text per line, run after the eight).
    #[test]
    #[ignore = "needs llama-server and the model; run by hand"]
    fn reference_texts_with_the_real_model() {
        let _g = SERIAL.locked();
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
        let own = std::env::var("TFL_REFINE_TEXTS").map_or(String::new(), |f| {
            std::fs::read_to_string(f).expect("TFL_REFINE_TEXTS")
        });
        let refs = (1..=8).map(|n| std::fs::read_to_string(format!("{dir}0{n}.txt")).unwrap());
        let own = own
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(String::from);
        for (i, input) in refs.chain(own).enumerate() {
            let n = i + 1;
            let t = Instant::now();
            let r = run(&c, &cfg, &input, t + Duration::from_secs(60));
            let ms = t.elapsed().as_millis();
            println!(
                "--- {n:02}: {ms} ms (deadline {} ms)",
                cfg.active_deadline_ms()
            );
            match r {
                Ok(Outcome::Accepted(o)) => println!("ACCEPTED: {o}"),
                Ok(Outcome::Rejected { output, reason }) => {
                    println!(
                        "REJECTED ({reason}), model said: {output}\nFINAL (raw kept): {}",
                        input.trim()
                    )
                }
                Ok(Outcome::Skipped(_)) => println!("SKIPPED"),
                Err(e) => println!("ERROR: {e}"),
            }
        }
        server().stop();
    }

    fn stored(c: &ModuleContext) -> Config {
        config(c)
    }

    fn subscribe_changes(c: &ModuleContext) -> Arc<std::sync::atomic::AtomicUsize> {
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n2 = n.clone();
        c.bus.subscribe(move |e| {
            if matches!(e, Event::SettingsChanged) {
                n2.fetch_add(1, O::SeqCst);
            }
        });
        n
    }

    fn preset(c: &ModuleContext, id: &str) -> Option<presets::Preset> {
        stored(c).presets.into_iter().find(|p| p.id == id)
    }

    #[test]
    fn state_lists_two_built_in_presets_then_the_users() {
        let _g = SERIAL.locked();
        let c = ctx(json!({}));
        let v = Refinement.command(&c, "state", Value::Null).unwrap();
        assert_eq!(v["active"], "minimal");
        let list = v["presets"].as_array().unwrap();
        let ids: Vec<_> = list.iter().map(|p| p["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            [
                "minimal",
                "copy_words",
                "wording",
                "summary",
                "action_items",
                "technical_specs",
                "llm_prompt",
                "tf-team-mail"
            ]
        );
        let kind_origin = |p: &Value| {
            (
                p["kind"].as_str().unwrap().to_string(),
                p["origin"].as_str().unwrap().to_string(),
            )
        };
        assert_eq!(kind_origin(&list[0]), ("clean".into(), "built_in".into()));
        assert!(list[0]["hint"].as_str().unwrap().ends_with('.'));
        let summary = &list[3];
        assert_eq!(kind_origin(summary), ("rewrite".into(), "user".into()));
        assert!(summary["hint"].is_null());
        assert!(summary["prompt"]
            .as_str()
            .unwrap()
            .starts_with("Summarize this transcript"));
        assert!(v["status"]["state"].is_string());
        assert!(v["server_dir"].is_null() && v["model_path"].is_null());
        assert!(v.get("old_path").is_none(), "no import any more");
    }

    /// Settings of a user who imported the old app's presets with an older
    /// version: they load as they are, the flag stays, nothing is seeded
    /// again or dropped, and what the user deletes stays deleted after a restart.
    #[test]
    fn settings_with_imported_presets_load_unchanged() {
        let _g = SERIAL.locked();
        let c = ctx(json!({"preset": "action_items"}));
        let before = c.settings.get().modules[NAME].clone();
        let active = stored(&c).active();
        assert_eq!(
            (active.name.as_str(), active.kind, active.origin),
            (
                "Action items",
                presets::Kind::Rewrite,
                presets::Origin::User
            )
        );
        assert_eq!(stored(&c).presets.len(), 6);
        // Starting the module stores nothing: the settings are already as they should be.
        let changes = subscribe_changes(&c);
        let _r = registry(&c);
        assert_eq!(c.settings.get().modules[NAME], before);
        assert_eq!(changes.load(O::SeqCst), 0);

        // editable, kind changeable, deletable; deleting the active one falls back to minimal
        let call = |m: &str, a: Value| Refinement.command(&c, m, a);
        call(
            "update",
            json!({"id": "wording", "name": "Polish", "kind": "rewrite"}),
        )
        .unwrap();
        assert_eq!(
            preset(&c, "wording").map(|p| (p.name, p.kind)),
            Some(("Polish".into(), presets::Kind::Rewrite))
        );
        call("delete", json!({"id": "action_items"})).unwrap();
        assert_eq!(stored(&c).preset, "minimal");
        // the flag of the older version is still in the file, untouched
        let m = c.settings.get().modules[NAME].clone();
        assert_eq!(m["legacy_seeded"], true);
        assert_eq!(m["presets"].as_array().unwrap().len(), 5);
        // "restart": the same settings, a new module start; the deleted one stays gone
        let _r = registry(&c);
        assert!(preset(&c, "action_items").is_none());
        assert_eq!(stored(&c).presets.len(), 5);
        assert_eq!(
            preset(&c, "tf-team-mail").map(|p| p.origin),
            Some(presets::Origin::Imported)
        );
        // the built-in ones stay built in
        assert!(call("delete", json!({"id": "copy_words"})).is_err());
    }

    #[test]
    fn create_makes_an_own_preset_the_active_one() {
        let _g = SERIAL.locked();
        let c = ctx(json!({}));
        let call = |a: Value| Refinement.command(&c, "create", a);
        let v =
            call(json!({"name": "Mail", "prompt": "Make it a mail.", "kind": "rewrite"})).unwrap();
        assert_eq!(v["id"], "user-1");
        let p = preset(&c, "user-1").unwrap();
        assert_eq!(
            (p.name.as_str(), p.prompt.as_str(), p.kind, p.origin),
            (
                "Mail",
                "Make it a mail.",
                presets::Kind::Rewrite,
                presets::Origin::User
            )
        );
        assert_eq!(stored(&c).preset, "user-1");
        assert_eq!(
            stored(&c).active_deadline_ms(),
            stored(&c).rewrite_deadline_ms()
        );
        // blanks: a free name, the Minimal prompt, clean
        assert_eq!(call(json!({})).unwrap()["id"], "user-2");
        let p = preset(&c, "user-2").unwrap();
        assert_eq!(
            (p.name.as_str(), p.prompt.as_str(), p.kind),
            ("New preset", presets::PROMPT_MINIMAL, presets::Kind::Clean)
        );
        assert_eq!(call(json!({"name": "  "})).unwrap()["id"], "user-3");
        assert_eq!(preset(&c, "user-3").unwrap().name, "New preset (2)");
        // a taken name gets a number, like a copy
        assert_eq!(call(json!({"name": "mail"})).unwrap()["id"], "user-4");
        assert_eq!(preset(&c, "user-4").unwrap().name, "mail (2)");
        // refused: a bad kind, a name that is too long; nothing changes
        let before = stored(&c);
        for a in [
            json!({"name": "x", "kind": "loud"}),
            json!({"name": "n".repeat(49)}),
        ] {
            assert!(call(a.clone()).is_err(), "{a}");
        }
        assert_eq!(stored(&c), before);
    }

    #[test]
    fn changing_the_kind_changes_the_guard_and_the_deadline() {
        let _g = SERIAL.locked();
        let c = ctx(json!({"deadline_ms": 900, "rewrite_deadline_ms": 4000, "preset": "summary"}));
        let call = |m: &str, a: Value| Refinement.command(&c, m, a).unwrap();
        let until = || Instant::now() + Duration::from_secs(3);
        let summary = "- Update nächste Woche";
        let (conn, _) = fake_server(Duration::ZERO, summary);
        set_override(Some(conn));
        let _r = registry(&c);
        assert_eq!(Refinement.text_stage().unwrap().as_millis(), 4000);
        assert_eq!(
            run(&c, &config(&c), TEXT, until()).unwrap(),
            Outcome::Accepted(summary.into())
        );
        // the same preset as a clean one: the same answer is discarded, the stage waits less
        call("update", json!({"id": "summary", "kind": "clean"}));
        assert_eq!(Refinement.text_stage().unwrap().as_millis(), 900);
        assert!(matches!(
            run(&c, &config(&c), TEXT, until()).unwrap(),
            Outcome::Rejected { .. }
        ));
        call("update", json!({"id": "summary", "kind": "rewrite"}));
        assert_eq!(Refinement.text_stage().unwrap().as_millis(), 4000);
        set_override(None);
    }

    #[test]
    fn presets_are_copied_changed_selected_and_deleted() {
        let _g = SERIAL.locked();
        let c = ctx(json!({}));
        let changes = subscribe_changes(&c);
        let call = |m: &str, a: Value| Refinement.command(&c, m, a);

        // a copy of one of the old presets: the user's own, same kind, active at once
        let v = call("duplicate", json!({"id": "summary"})).unwrap();
        assert_eq!(v["id"], "user-1");
        let cfg = stored(&c);
        assert_eq!(cfg.preset, "user-1");
        let p = preset(&c, "user-1").unwrap();
        assert_eq!(
            (p.name.as_str(), p.kind, p.origin),
            (
                "Summary (copy)",
                presets::Kind::Rewrite,
                presets::Origin::User
            )
        );
        assert_eq!(p.prompt, preset(&c, "summary").unwrap().prompt);
        assert_eq!(cfg.active_deadline_ms(), cfg.rewrite_deadline_ms());
        assert_eq!(changes.load(O::SeqCst), 1, "the window is told");
        // a second copy gets a free name; a built-in one can be copied too
        call("duplicate", json!({"id": "summary"})).unwrap();
        assert_eq!(preset(&c, "user-2").unwrap().name, "Summary (copy) (2)");
        call("duplicate", json!({"id": "copy_words"})).unwrap();
        assert_eq!(
            preset(&c, "user-3").unwrap().prompt,
            presets::PROMPT_COPY_WORDS
        );

        // rename, edit the prompt, change the kind
        call(
            "update",
            json!({"id": "user-1", "name": "Short notes", "prompt": "Make three bullets.", "kind": "clean"}),
        )
        .unwrap();
        let p = preset(&c, "user-1").unwrap();
        assert_eq!(
            (p.name.as_str(), p.prompt.as_str(), p.kind),
            ("Short notes", "Make three bullets.", presets::Kind::Clean)
        );
        assert_eq!(
            stored(&c).active().id,
            "user-3",
            "the last copy is the active one"
        );
        call("select", json!({"id": "user-1"})).unwrap();
        assert_eq!(stored(&c).active().kind, presets::Kind::Clean);

        // refused changes leave everything as it was
        let before = stored(&c);
        for (m, a) in [
            ("update", json!({"id": "user-1", "name": ""})),
            (
                "update",
                json!({"id": "user-1", "name": "summary (COPY) (2)"}),
            ),
            ("update", json!({"id": "user-1", "kind": "loud"})),
            ("update", json!({"id": "minimal", "name": "x"})),
            ("update", json!({"id": "nope", "name": "x"})),
            ("update", json!({"name": "x"})),
            ("select", json!({"id": "nope"})),
            ("delete", json!({"id": "copy_words"})),
            ("delete", json!({"id": "nope"})),
            ("duplicate", json!({"id": "nope"})),
        ] {
            assert!(call(m, a.clone()).is_err(), "{m} {a}");
        }
        assert_eq!(stored(&c), before);

        // select a built-in one, then delete the active own one: back to the default
        call("select", json!({"id": "copy_words"})).unwrap();
        assert_eq!(stored(&c).preset, "copy_words");
        call("select", json!({"id": "user-1"})).unwrap();
        call("delete", json!({"id": "user-1"})).unwrap();
        let cfg = stored(&c);
        assert_eq!((cfg.preset.as_str(), cfg.presets.len()), ("minimal", 6 + 2));
        // the choice and the list are in the settings, the switch was not touched
        let m = &c.settings.get().modules[NAME];
        assert_eq!(m["enabled"], true);
        assert_eq!(m["preset"], "minimal");
        assert_eq!(m["presets"].as_array().unwrap().len(), 8);
    }

    #[test]
    fn a_rewrite_preset_sends_its_prompt_and_is_checked_by_the_basic_rules() {
        let _g = SERIAL.locked();
        let until = || Instant::now() + Duration::from_secs(3);
        let summary = "- Update nächste Woche";
        let (conn, _) = fake_server(Duration::ZERO, summary);
        let port = conn.port;
        set_override(Some(conn));

        // clean: a summary is discarded
        let c = ctx(json!({"preset": "copy_words"}));
        assert!(matches!(
            run(&c, &config(&c), TEXT, until()).unwrap(),
            Outcome::Rejected { .. }
        ));
        let body = last_body(port);
        assert!(
            body.contains("copy editor"),
            "the active prompt is sent: {body}"
        );
        assert!(body.contains("\"max_tokens\":"), "{body}");

        // rewrite: the same answer is the result, and the summary prompt went out
        let c = ctx(json!({"preset": "summary"}));
        assert_eq!(
            run(&c, &config(&c), TEXT, until()).unwrap(),
            Outcome::Accepted(summary.into())
        );
        let body = last_body(port);
        assert!(body.contains("Summarize this transcript"), "{body}");
        assert!(
            body.contains("same language as the transcript"),
            "the language line is part of the stored prompt"
        );

        // nonsense is discarded for a rewrite too
        let (conn, _) = fake_server(Duration::ZERO, "Sure! Here is a summary: - Update");
        set_override(Some(conn));
        assert_eq!(
            run(&c, &config(&c), TEXT, until()).unwrap(),
            Outcome::Rejected {
                output: "Sure! Here is a summary: - Update".into(),
                reason: "model replied to the speaker instead of editing"
            }
        );

        // a rewrite works on a short text that a clean one leaves alone
        let (conn, hits) = fake_server(
            Duration::ZERO,
            "You are a helpful writer. Write a short mail to Jan.",
        );
        set_override(Some(conn));
        let c = ctx(json!({"preset": "llm_prompt"}));
        assert!(matches!(
            run(&c, &config(&c), "Schreib eine Mail an Jan", until()).unwrap(),
            Outcome::Accepted(_)
        ));
        assert_eq!(hits.load(O::SeqCst), 1);
        let c = ctx(json!({}));
        assert_eq!(
            run(&c, &config(&c), "Schreib eine Mail an Jan", until()).unwrap(),
            Outcome::Skipped("text too short to refine")
        );
        assert_eq!(hits.load(O::SeqCst), 1);
        set_override(None);
    }

    #[test]
    fn the_stage_waits_as_long_as_its_kind_allows() {
        let _g = SERIAL.locked();
        let c = ctx(json!({"deadline_ms": 900, "rewrite_deadline_ms": 4000}));
        let r = registry(&c);
        let deadline = || Refinement.text_stage().unwrap().as_millis();
        assert_eq!(deadline(), 900);
        let pick = |id: &str| {
            Refinement
                .command(&c, "select", json!({ "id": id }))
                .unwrap()
        };
        pick("summary");
        assert_eq!(
            deadline(),
            4000,
            "a rewrite writes more, so it may wait longer"
        );
        pick("minimal");
        assert_eq!(deadline(), 900);
        // and the stage really waits that long: 1.2 s is too slow for clean, fine for rewrite
        let answer = "- Update nächste Woche veröffentlichen";
        let (conn, _) = fake_server(Duration::from_millis(1200), answer);
        set_override(Some(conn));
        pick("summary");
        assert_eq!(r.run(TEXT), answer);
        pick("minimal");
        assert_eq!(r.run(TEXT), TEXT, "missed deadline: the raw text");
        set_override(None);
    }

    #[test]
    fn the_stage_trace_gives_short_reasons_without_the_dictated_text() {
        let _g = SERIAL.locked();
        let one = |c: &ModuleContext, text: &str| {
            let r = registry(c);
            let (_, traces) = r.run_traced(text);
            assert_eq!(traces.len(), 1);
            traces.into_iter().next().unwrap()
        };
        let exe = std::env::current_exe().unwrap();
        let c = ctx(json!({"model_path": exe.to_string_lossy()}));
        let named = std::env::var_os("TFL_REFINE_MODEL").is_none();
        let model_name = exe.file_name().unwrap().to_string_lossy().to_string();
        let words: Vec<String> = TEXT.split_whitespace().map(|w| w.to_lowercase()).collect();
        let clean = |reason: &Option<String>| {
            let r = reason.as_deref().unwrap_or("").to_lowercase();
            assert!(r.len() < 70, "{r}");
            assert!(!r.contains('\\') && !r.contains(':'), "no path in {r}");
            for w in words.iter().filter(|w| w.len() > 5) {
                assert!(!r.contains(w.as_str()), "{r} repeats {w}");
            }
        };

        // too short: skipped with a reason, no model named
        let (conn, _) = fake_server(Duration::ZERO, "x");
        set_override(Some(conn));
        let t = one(&c, "Okay, mach das.");
        assert_eq!(
            (t.outcome, t.reason.as_deref(), t.model),
            ("skipped", Some("text too short to refine"), None)
        );

        // the guard discards a translation
        let (conn, _) = fake_server(
            Duration::ZERO,
            "I wanted to say briefly that we are releasing the update next week",
        );
        set_override(Some(conn));
        let t = one(&c, TEXT);
        assert_eq!(t.outcome, "rejected");
        assert_eq!(
            t.reason.as_deref(),
            Some("result contains many words that were not spoken")
        );
        clean(&t.reason);
        if named {
            assert_eq!(
                t.model.as_deref(),
                Some(model_name.as_str()),
                "the stage names the model file"
            );
            assert_eq!(Refinement.model(&c).as_deref(), Some(model_name.as_str()));
        }

        // accepted: changed, no reason
        let (conn, _) = fake_server(
            Duration::ZERO,
            "Ich wollte kurz sagen, dass wir das Update nächste Woche veröffentlichen.",
        );
        set_override(Some(conn));
        let t = one(&c, TEXT);
        assert_eq!((t.outcome, t.reason), ("changed", None));

        // a server that does not answer: a sentence, not the error text
        set_override(Some(server::Conn {
            port: 9,
            api_key: "k".into(),
        }));
        let t = one(&c, TEXT);
        assert_eq!(t.outcome, "failed");
        assert_eq!(t.reason.as_deref(), Some("model server not reachable"));
        clean(&t.reason);
        set_override(None);

        // no runtime installed
        if std::env::var_os("TFL_REFINE_DIR").is_none() {
            let c = ctx(json!({"server_dir": r"Z:\nope"}));
            let t = one(&c, TEXT);
            assert_eq!(
                (t.outcome, t.reason.as_deref()),
                ("failed", Some("refinement runtime not installed"))
            );
        }
    }

    #[test]
    fn info_names_runtime_model_and_preset() {
        let c = ctx(json!({"preset": "summary", "server_dir": r"Z:\nope"}));
        let info = Refinement.info(&c);
        let get = |k: &str| info.iter().find(|(l, _)| l == k).map(|(_, v)| v.as_str());
        assert_eq!(get("Preset"), Some("Summary (rewrite)"));
        assert_eq!(get(crate::modules::INFO_STATE), Some("stopped"));
        if std::env::var_os("TFL_REFINE_DIR").is_none() {
            assert_eq!(get("Runtime"), Some("not installed"));
        }
        assert!(get("Model").is_some());
    }

    #[test]
    fn failure_reasons_cover_the_errors_of_the_server_module() {
        for (e, why) in [
            (
                "Refinement is not set up yet (runtime missing at C:\\x\\llama-server.exe). It downloads on the Setup page.",
                "refinement runtime not installed",
            ),
            (
                "Refinement is not set up yet (model missing at C:\\m.gguf). It downloads on the Setup page.",
                "refinement model file not found",
            ),
            (
                "Refinement runtime could not start: os error 5",
                "refinement runtime could not start",
            ),
            (
                "Refinement runtime stopped during start (exit code: 1). Last log lines: x",
                "refinement runtime stopped during start",
            ),
            (
                "Refinement runtime did not answer within 120 s.",
                "refinement runtime did not start in time",
            ),
            (
                "runtime start used up the deadline",
                "model start used up the time limit",
            ),
            (
                "refinement request timed out",
                "model did not answer in time",
            ),
            (
                "refinement request failed: http://127.0.0.1:8232/v1: connection refused",
                "model server not reachable",
            ),
            ("refinement HTTP 500", "model server returned an error"),
            (
                "something else with Zebrafinkenquartett",
                "refinement failed",
            ),
        ] {
            assert_eq!(failure_reason(e), why, "{e}");
        }
    }

    #[test]
    fn the_test_call_names_the_preset_and_what_the_rules_made_of_it() {
        let _g = SERIAL.locked();
        let c = ctx(json!({"preset": "summary"}));
        let (conn, _) = fake_server(
            Duration::ZERO,
            "- Update übernächste Woche\n- Meeting am Donnerstag",
        );
        set_override(Some(conn));
        let v = Refinement.command(&c, "test", Value::Null).unwrap();
        assert_eq!(
            (
                v["accepted"].as_bool(),
                v["kind"].as_str(),
                v["preset"].as_str()
            ),
            (Some(true), Some("rewrite"), Some("Summary"))
        );
        // the same answer under a clean preset: discarded, with the reason
        let c = ctx(json!({"preset": "minimal"}));
        let v = Refinement.command(&c, "test", Value::Null).unwrap();
        assert_eq!(v["accepted"], false);
        assert!(v["note"]
            .as_str()
            .unwrap()
            .starts_with("Result would be discarded:"));
        set_override(None);
    }

    #[test]
    fn changed_runtime_and_model_paths_must_fit() {
        let dir = std::env::temp_dir().join(format!("tfl-refine-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (exe, model, text) = (
            dir.join("llama-server.exe"),
            dir.join("m.gguf"),
            dir.join("m.bin"),
        );
        for f in [&exe, &model, &text] {
            std::fs::write(f, "x").unwrap();
        }
        let check = |before: Value, after: Value| Refinement.check_settings(&before, &after);
        let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
        // good values, and nothing set at all
        check(
            Value::Null,
            json!({"server_dir": s(&dir), "model_path": s(&model)}),
        )
        .unwrap();
        check(
            json!({"server_dir": "Z:gone"}),
            json!({"server_dir": null, "model_path": ""}),
        )
        .unwrap();
        // a folder without the runtime, a file that is not a model, a folder that is not there
        let (field, msg) =
            check(Value::Null, json!({"server_dir": s(&std::env::temp_dir())})).unwrap_err();
        assert_eq!(
            (field.as_str(), msg.as_str()),
            ("server_dir", "This folder has no llama-server.exe.")
        );
        let (field, msg) = check(Value::Null, json!({"model_path": s(&text)})).unwrap_err();
        assert_eq!(
            (field.as_str(), msg.as_str()),
            ("model_path", "Choose a .gguf file.")
        );
        assert_eq!(
            check(Value::Null, json!({"server_dir": "Z:gone"}))
                .unwrap_err()
                .0,
            "server_dir"
        );
        // only a change is checked: a path that went away does not block saving the rest
        let gone = json!({"server_dir": "Z:gone", "model_path": "Z:gone.gguf"});
        check(
            gone.clone(),
            json!({"server_dir": "Z:gone", "model_path": "Z:gone.gguf", "preset": "minimal"}),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn warm_up_on_recording_only_when_stopped_and_possible() {
        let _g = SERIAL.locked(); // `Recording` clears what another test prepared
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
