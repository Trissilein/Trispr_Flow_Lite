//! Vocabulary. Default OFF. Your terms go into Whisper's prompt
//! (`engine_prompt`), correction pairs (heard -> correct) fix the text after
//! transcription (a text stage), and an opt-in learner suggests new pairs from
//! what you correct right after a paste. Suggestions wait for Accept or
//! Reject in the settings window. Everything stays in settings.json under
//! `modules.vocab`: local, no sync.
//!
//! Stage order: `stage_order` -10 runs this pass BEFORE refinement, so the
//! refiner already sees the corrected words. It is a silent stage (a word
//! replacement, microseconds): alone it does not show "refining". Matching
//! is whole-word and case-insensitive; the stage exists only while there is
//! at least one pair.
//!
//! `module_call` methods: `state`, `add_term`, `remove_term`, `add_rule`,
//! `remove_rule`, `accept`, `reject`, `import`.

mod import;
mod learn;
#[cfg(windows)]
mod watch;
mod words;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use crate::core::pipeline::PipelineState;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use words::{clean, same, Rule};

const NAME: &str = "vocab";
const MAX_TERMS: usize = 200;
const MAX_RULES: usize = 200;
const MAX_SUGGESTIONS: usize = 30;
const MAX_REJECTED: usize = 50;
const MAX_TERM_CHARS: usize = 64;
/// The pass takes microseconds; the deadline only guards against a bug.
const STAGE_DEADLINE: Duration = Duration::from_millis(300);

/// `text_stage` has no context: whether any pair exists lives here.
static HAS_RULES: AtomicBool = AtomicBool::new(false);
/// Text of the last dictation, kept from `text_ready` until its `pasted`.
static LAST_TEXT: Mutex<Option<String>> = Mutex::new(None);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    /// Learn from corrections after a paste. Off by default.
    learning: bool,
    /// Oldest first.
    terms: Vec<String>,
    rules: Vec<Rule>,
    suggestions: Vec<Suggestion>,
    /// Pairs the user rejected: never suggested again.
    rejected: Vec<Rule>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Suggestion {
    from: String,
    to: String,
    /// Separate windows in which this correction was seen.
    count: u32,
    last_ms: u64,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn pair_eq(a: (&str, &str), b: (&str, &str)) -> bool {
    same(a.0, b.0) && same(a.1, b.1)
}

impl Config {
    fn add_term(&mut self, term: &str) -> bool {
        let t = clean(term);
        if t.is_empty()
            || t.chars().count() > MAX_TERM_CHARS
            || self.terms.iter().any(|x| same(x, &t))
        {
            return false;
        }
        self.terms.push(t);
        true
    }

    /// A rule for a word that already has one is not added: the user's rule wins.
    fn add_rule(&mut self, from: &str, to: &str) -> Result<bool, String> {
        let (from, to) = (clean(from), clean(to));
        if from.is_empty() || to.is_empty() {
            return Err("Both words are needed.".into());
        }
        if from == to {
            return Err("The two words are the same.".into());
        }
        if !from.starts_with(char::is_alphanumeric) || from.chars().count() > words::MAX_KEY_CHARS {
            return Err("The heard word must start with a letter or digit.".into());
        }
        if self.rules.iter().any(|r| same(&r.from, &from)) {
            return Ok(false);
        }
        self.add_term(&to);
        self.rules.push(Rule { from, to });
        Ok(true)
    }

    /// Merge pairs from one window into the suggestions.
    fn remember(&mut self, pairs: &[learn::Pair], now: u64) -> usize {
        let mut added = 0;
        for (from, to) in pairs {
            let known = self
                .rejected
                .iter()
                .any(|r| pair_eq((&r.from, &r.to), (from, to)))
                || self.rules.iter().any(|r| same(&r.from, from));
            if known {
                continue;
            }
            match self
                .suggestions
                .iter_mut()
                .find(|s| pair_eq((&s.from, &s.to), (from, to)))
            {
                Some(s) => {
                    s.count += 1;
                    s.last_ms = now;
                }
                None => self.suggestions.push(Suggestion {
                    from: from.clone(),
                    to: to.clone(),
                    count: 1,
                    last_ms: now,
                }),
            }
            added += 1;
        }
        added
    }

    fn take_suggestion(&mut self, from: &str, to: &str) -> Option<Suggestion> {
        let i = self
            .suggestions
            .iter()
            .position(|s| pair_eq((&s.from, &s.to), (from, to)))?;
        Some(self.suggestions.remove(i))
    }

    /// Over the cap the oldest entries go.
    fn cap(&mut self) {
        fn cut<T>(v: &mut Vec<T>, max: usize) {
            v.drain(..v.len().saturating_sub(max));
        }
        cut(&mut self.terms, MAX_TERMS);
        cut(&mut self.rules, MAX_RULES);
        cut(&mut self.rejected, MAX_REJECTED);
        self.suggestions
            .sort_by_key(|s| std::cmp::Reverse(s.last_ms));
        self.suggestions.truncate(MAX_SUGGESTIONS);
    }
}

fn config(ctx: &ModuleContext) -> Config {
    ctx.settings.get().module_config(NAME)
}

fn refresh(cfg: &Config) {
    HAS_RULES.store(!cfg.rules.is_empty(), Ordering::Relaxed);
}

/// Read, change and write the lists under the settings write lock, so a
/// learning window and a click in the settings window never lose each
/// other's change. `learning` is not written here (the switch owns it).
fn edit<T>(
    ctx: &ModuleContext,
    f: impl FnOnce(&mut Config) -> Result<T, String>,
) -> Result<T, String> {
    let out = {
        let _serial = ctx.settings.write_lock();
        let mut cfg = config(ctx);
        let out = f(&mut cfg)?;
        cfg.cap();
        let mut lists = serde_json::to_value(&cfg).map_err(|e| e.to_string())?;
        if let Some(o) = lists.as_object_mut() {
            o.remove("learning");
        }
        let next = ctx
            .settings
            .preview(&json!({ "modules": { NAME: lists } }))?;
        ctx.settings.commit(next)?;
        refresh(&cfg);
        out
    };
    ctx.bus.publish(Event::SettingsChanged);
    Ok(out)
}

fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{NAME}: '{key}' missing"))
}

fn state(cfg: &Config) -> Value {
    let suggestions: Vec<Value> = cfg
        .suggestions
        .iter()
        .map(|s| json!({ "from": s.from, "to": s.to, "count": s.count, "adds_rule": learn::becomes_rule(&s.from, &s.to) }))
        .collect();
    json!({
        "learning": cfg.learning,
        "terms": cfg.terms,
        "rules": cfg.rules,
        "suggestions": suggestions,
        "old_path": import::old_path(),
        "hooks_installed": hooks_installed(),
        "prompt": words::prompt(&cfg.terms, &targets(cfg)),
    })
}

fn targets(cfg: &Config) -> Vec<&str> {
    cfg.rules.iter().map(|r| r.to.as_str()).collect()
}

fn import_from(ctx: &ModuleContext, path: Option<&str>) -> Result<Value, String> {
    let path = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => std::path::PathBuf::from(p),
        None => import::old_path()
            .ok_or("No Trispr Flow settings found. Enter the path of its settings.json.")?,
    };
    let old = import::read(&path)?;
    edit(ctx, |cfg| {
        let terms = old.terms.iter().filter(|t| cfg.add_term(t)).count();
        let rules = old
            .rules
            .iter()
            .filter(|r| cfg.add_rule(&r.from, &r.to) == Ok(true))
            .count();
        Ok(json!({ "path": path, "terms": terms, "rules": rules, "rules_off": old.rules_off }))
    })
}

#[cfg(windows)]
fn hooks_installed() -> usize {
    watch::HOOKS.load(Ordering::SeqCst)
}
#[cfg(not(windows))]
fn hooks_installed() -> usize {
    0
}

/// The window after a paste. Only one at a time.
#[cfg(windows)]
static WINDOW: Mutex<Option<watch::Window>> = Mutex::new(None);

/// End the running window: `learn` false drops what it saw.
fn end_window(learn: bool) {
    #[cfg(windows)]
    if let Some(w) = WINDOW.lock().unwrap_or_else(|e| e.into_inner()).take() {
        w.end(learn);
    }
    let _ = learn;
}

#[cfg(windows)]
fn start_window(ctx: &ModuleContext, pasted: String, target: Option<isize>) {
    end_window(false);
    let ctx = ctx.clone();
    let w = watch::start(target, move |obs, reason| {
        let pairs = learn::observe(&pasted, &obs);
        log::info!(
            "vocab: window ended ({reason}), {} observations, {} pairs",
            obs.len(),
            pairs.len()
        );
        if pairs.is_empty() || !config(&ctx).learning {
            return;
        }
        if let Err(e) = edit(&ctx, |c| Ok(c.remember(&pairs, now_ms()))) {
            log::warn!("vocab: suggestions not saved: {e}");
        }
    });
    *WINDOW.lock().unwrap_or_else(|e| e.into_inner()) = w;
}
#[cfg(not(windows))]
fn start_window(_: &ModuleContext, _: String, _: Option<isize>) {}

pub struct Vocab;

impl Module for Vocab {
    fn name(&self) -> &'static str {
        NAME
    }

    fn default_enabled(&self) -> bool {
        false
    }

    fn init(&self, ctx: &ModuleContext) -> Result<(), String> {
        refresh(&config(ctx));
        Ok(())
    }

    fn on_event(&self, ctx: &ModuleContext, event: &Event) {
        match event {
            Event::TextReady { text, .. } => {
                let keep = config(ctx).learning.then(|| text.clone());
                *LAST_TEXT.lock().unwrap_or_else(|e| e.into_inner()) = keep;
            }
            Event::Pasted { target, .. } => {
                let text = LAST_TEXT.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(text) = text.filter(|_| config(ctx).learning) {
                    start_window(ctx, text, *target);
                }
            }
            // A new dictation ends the window: what the user did so far counts.
            Event::StateChanged {
                state: PipelineState::Recording,
            } => end_window(true),
            Event::SettingsChanged => {
                let cfg = config(ctx);
                refresh(&cfg);
                if !cfg.learning {
                    end_window(false);
                }
            }
            _ => {}
        }
    }

    fn text_stage(&self) -> Option<Duration> {
        HAS_RULES.load(Ordering::Relaxed).then_some(STAGE_DEADLINE)
    }

    /// Before refinement (order 0), so the refiner sees corrected words.
    fn stage_order(&self) -> i32 {
        -10
    }

    /// A word replacement: no "refining" state for it.
    fn silent_stage(&self) -> bool {
        true
    }

    fn transform_text(&self, ctx: &ModuleContext, text: &str) -> Result<String, String> {
        Ok(words::apply(text, &config(ctx).rules))
    }

    fn engine_prompt(&self, ctx: &ModuleContext) -> Option<String> {
        let cfg = config(ctx);
        words::prompt(&cfg.terms, &targets(&cfg))
    }

    fn command(&self, ctx: &ModuleContext, method: &str, args: Value) -> Result<Value, String> {
        match method {
            "state" => Ok(state(&config(ctx))),
            "add_term" => {
                let t = arg(&args, "term")?;
                edit(ctx, |c| Ok(c.add_term(t))).map(Value::Bool)
            }
            "remove_term" => {
                let t = arg(&args, "term")?;
                edit(ctx, |c| {
                    c.terms.retain(|x| !same(x, t));
                    Ok(Value::Null)
                })
            }
            "add_rule" => {
                let (from, to) = (arg(&args, "from")?, arg(&args, "to")?);
                edit(ctx, |c| c.add_rule(from, to)).map(Value::Bool)
            }
            "remove_rule" => {
                let from = arg(&args, "from")?;
                edit(ctx, |c| {
                    c.rules.retain(|r| !same(&r.from, from));
                    Ok(Value::Null)
                })
            }
            "accept" => {
                let (from, to) = (arg(&args, "from")?, arg(&args, "to")?);
                edit(ctx, |c| {
                    let s = c
                        .take_suggestion(from, to)
                        .ok_or("This suggestion is gone.")?;
                    if learn::becomes_rule(&s.from, &s.to) {
                        c.add_rule(&s.from, &s.to)?;
                    } else {
                        c.add_term(&s.to);
                    }
                    Ok(Value::Null)
                })
            }
            "reject" => {
                let (from, to) = (arg(&args, "from")?, arg(&args, "to")?);
                edit(ctx, |c| {
                    if let Some(s) = c.take_suggestion(from, to) {
                        c.rejected.push(Rule {
                            from: s.from,
                            to: s.to,
                        });
                    }
                    Ok(Value::Null)
                })
            }
            "import" => import_from(ctx, args.get("path").and_then(Value::as_str)),
            _ => Err(format!("{NAME}: unknown method '{method}'")),
        }
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        end_window(false);
        HAS_RULES.store(false, Ordering::Relaxed);
        *LAST_TEXT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::EventBus;
    use crate::core::pipeline::TextStages;
    use crate::core::settings::{Settings, SettingsStore};
    use crate::modules::Registry;
    use std::sync::Arc;

    /// Module tests share HAS_RULES and LAST_TEXT.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn ctx(extra: Value) -> ModuleContext {
        let mut s = Settings::default();
        let mut m = json!({ "enabled": true });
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

    fn call(c: &ModuleContext, method: &str, args: Value) -> Result<Value, String> {
        Vocab.command(c, method, args)
    }

    #[test]
    fn off_by_default_and_no_stage_without_pairs() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!Vocab.default_enabled());
        let c = ctx(json!({ "terms": ["Codex"] }));
        let r = Registry::new(vec![Arc::new(Vocab)]);
        r.start(c.clone());
        assert!(!r.has_stage(), "terms alone add no text stage");
        assert_eq!(r.engine_prompt().as_deref(), Some("Codex."));
        call(&c, "add_rule", json!({ "from": "Kodex", "to": "Codex" })).unwrap();
        assert!(r.has_stage());
        assert_eq!(
            r.run("Der Kodex, nicht die Kodexe."),
            "Der Codex, nicht die Kodexe."
        );
        r.shutdown_all();
        assert!(!r.has_stage());
        assert_eq!(r.engine_prompt(), None);
    }

    #[test]
    fn terms_and_rules_through_commands() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let c = ctx(json!({ "learning": true }));
        assert_eq!(
            call(&c, "add_term", json!({ "term": " Trispr " })).unwrap(),
            true
        );
        assert_eq!(
            call(&c, "add_term", json!({ "term": "trispr" })).unwrap(),
            false,
            "duplicate"
        );
        assert_eq!(
            call(
                &c,
                "add_rule",
                json!({ "from": "Whats App", "to": "WhatsUp" })
            )
            .unwrap(),
            true
        );
        assert_eq!(
            call(
                &c,
                "add_rule",
                json!({ "from": "whats app", "to": "Other" })
            )
            .unwrap(),
            false,
            "user's rule wins"
        );
        assert!(call(&c, "add_rule", json!({ "from": "x", "to": "x" })).is_err());
        assert!(call(&c, "add_term", json!({})).is_err());
        let st = call(&c, "state", Value::Null).unwrap();
        assert_eq!(
            st["terms"],
            json!(["Trispr", "WhatsUp"]),
            "rule target becomes a term"
        );
        assert_eq!(st["learning"], true, "lists written, switch untouched");
        assert_eq!(st["prompt"], "Trispr, WhatsUp.");
        call(&c, "remove_rule", json!({ "from": "WHATS APP" })).unwrap();
        call(&c, "remove_term", json!({ "term": "TRISPR" })).unwrap();
        let st = call(&c, "state", Value::Null).unwrap();
        assert_eq!(
            (st["rules"].as_array().unwrap().len(), st["terms"].clone()),
            (0, json!(["WhatsUp"]))
        );
        assert!(
            c.settings.get().module_enabled(NAME, false),
            "enabled untouched"
        );
    }

    #[test]
    fn suggestions_accept_reject_and_caps() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let c = ctx(json!({}));
        let pairs = vec![
            ("Kodex".to_string(), "Codex".to_string()),
            ("Zug".into(), "Zeug".into()),
            ("Kloud".into(), "Claude".into()),
        ];
        edit(&c, |cfg| Ok(cfg.remember(&pairs, 1))).unwrap();
        edit(&c, |cfg| Ok(cfg.remember(&pairs[..1], 2))).unwrap();
        let st = call(&c, "state", Value::Null).unwrap();
        assert_eq!(
            st["suggestions"][0],
            json!({ "from": "Kodex", "to": "Codex", "count": 2, "adds_rule": true })
        );
        call(&c, "accept", json!({ "from": "kodex", "to": "codex" })).unwrap();
        call(&c, "accept", json!({ "from": "Zug", "to": "Zeug" })).unwrap();
        call(&c, "reject", json!({ "from": "Kloud", "to": "Claude" })).unwrap();
        let cfg = config(&c);
        assert_eq!(
            cfg.rules,
            vec![Rule {
                from: "Kodex".into(),
                to: "Codex".into()
            }]
        );
        assert_eq!(cfg.terms, vec!["Codex", "Zeug"], "short word: term only");
        assert!(cfg.suggestions.is_empty());
        assert!(
            call(&c, "accept", json!({ "from": "Kodex", "to": "Codex" })).is_err(),
            "gone"
        );
        // Rejected and already-ruled pairs do not come back.
        assert_eq!(
            edit(&c, |cfg| Ok(cfg.remember(&pairs, 3))).unwrap(),
            1,
            "only Zug -> Zeug again"
        );
        let many: Vec<_> = (0..300)
            .map(|n| (format!("Wort{n}x"), format!("Wort{n}y")))
            .collect();
        edit(&c, |cfg| {
            for (n, t) in many.iter().enumerate() {
                cfg.add_term(&t.0);
                cfg.remember(std::slice::from_ref(t), n as u64);
            }
            Ok(())
        })
        .unwrap();
        let cfg = config(&c);
        assert_eq!(
            (cfg.terms.len(), cfg.suggestions.len()),
            (MAX_TERMS, MAX_SUGGESTIONS)
        );
        assert_eq!(cfg.terms.last().unwrap(), "Wort299x", "newest kept");
        assert_eq!(cfg.suggestions[0].from, "Wort299x", "newest first");
    }

    #[test]
    fn learning_window_only_with_learning_on() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let ready = Event::TextReady {
            raw: "x".into(),
            text: "Hallo Kodex".into(),
            id: 1,
            duration_ms: 900,
            language: None,
            at_ms: 0,
        };
        let c = ctx(json!({}));
        Vocab.on_event(&c, &ready);
        assert!(
            LAST_TEXT.lock().unwrap().is_none(),
            "learning off: the text is not even kept"
        );
        let c = ctx(json!({ "learning": true }));
        Vocab.on_event(&c, &ready);
        assert_eq!(LAST_TEXT.lock().unwrap().as_deref(), Some("Hallo Kodex"));
        Vocab.shutdown(&c);
        assert!(LAST_TEXT.lock().unwrap().is_none());
    }

    #[test]
    fn import_merges_without_duplicates() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let p = std::env::temp_dir().join(format!("tfl-vocab-merge-{}.json", std::process::id()));
        std::fs::write(&p, json!({ "vocab_terms": ["Codex", "MemPalace"], "postproc_custom_vocab": { "Kodex": "Codex", "Wispr": "Whisper" } }).to_string()).unwrap();
        let c = ctx(json!({ "terms": ["codex"], "rules": [{ "from": "kodex", "to": "Codex" }] }));
        let r = call(&c, "import", json!({ "path": p })).unwrap();
        assert_eq!(
            (r["terms"].clone(), r["rules"].clone()),
            (json!(1), json!(1))
        );
        let again = call(&c, "import", json!({ "path": p })).unwrap();
        assert_eq!(
            (again["terms"].clone(), again["rules"].clone()),
            (json!(0), json!(0)),
            "idempotent"
        );
        let cfg = config(&c);
        assert_eq!(cfg.terms, vec!["codex", "MemPalace", "Whisper"]);
        let _ = std::fs::remove_file(p);
        assert!(call(&c, "import", json!({ "path": "Z:\\nope\\settings.json" })).is_err());
    }
}
