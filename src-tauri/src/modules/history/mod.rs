//! History: every dictation that has text, kept on this PC in one file per
//! month under `history/` in the data folder (see `store`), also one that was not pasted
//! (cancelled, dropped, failed): its status says so. Default ON. Disk work
//! runs on the module's own event thread, never on the pipeline. The module
//! has its own window (page `window.html`, opened from the tray).
//!
//! `module_call` methods: `list` (alias `search`), `delete`, `clear`, `export`, `import` (an export in JSON, merged;
//! `commit` false only counts),
//! `months` (the folder and what each month file holds), `delete_month`,
//! `retention` (how many months are kept; older month files are removed).

mod export;
mod store;

use super::{Module, ModuleContext, WindowSpec};
use crate::core::dictation::Dictation;
use crate::core::errors::io_message;
use crate::core::events::Event;
use crate::core::paths::{is_network, NETWORK_REFUSED};
use crate::core::Lock;
use export::Format;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use store::{Store, DIR, LEGACY};

const NAME: &str = "history";
const PAGE: usize = 50;
const PAGE_MAX: usize = 200;

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Config {
    enabled: bool,
    /// `txt`, `md` or `json`: what the window offers first.
    export_format: String,
    /// Months kept besides the current one; older month files are removed at the
    /// start and when this changes. 0 = forever. The select in the Storage panel.
    retention_months: u32,
    /// The export folder chosen in the window; none = Documents.
    export_dir: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            export_format: "md".into(),
            retention_months: 12,
            export_dir: None,
        }
    }
}

fn config(ctx: &ModuleContext) -> Config {
    ctx.settings.get().module_config(NAME)
}

/// `Module` has no per-instance state in the registry, so the open file lives here.
static STORE: Mutex<Option<Store>> = Mutex::new(None);
/// The last write failed (and was reported): the next failure stays quiet.
static FAILING: AtomicBool = AtomicBool::new(false);

fn store() -> MutexGuard<'static, Option<Store>> {
    STORE.locked()
}

pub struct History;

/// The newest month is read at the start; this reads the older ones in the
/// background, one at a time (the lock is free in between), newest first. It ends
/// when none is left or the module is shut down.
fn read_older_months() {
    let work = || loop {
        let more = store().as_mut().map(Store::load_next); // the lock is free again after this line
        if more != Some(true) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    if let Err(e) = crate::core::spawn("history-load", work) {
        log::warn!("history: cannot start the reading of older months: {e}");
    }
}

fn text<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

use crate::core::unix_ms as now_ms;

/// Write the export. `path` may be a directory or a file; none = Documents.
fn export_to(
    ctx: &ModuleContext,
    (entries, format, with_original): (Vec<store::Entry>, Format, bool),
    path: Option<PathBuf>,
    off_min: i32,
) -> Result<Value, String> {
    if path
        .as_deref()
        .is_some_and(|p| is_network(&p.to_string_lossy()))
    {
        return Err(NETWORK_REFUSED.into());
    }
    let target = match path {
        Some(p) if !p.is_dir() && p.extension().is_some() => p,
        other => other.unwrap_or_else(|| ctx.documents_dir()).join(format!(
            "trispr-flow-lite-history-{}.{}",
            export::file_stamp(now_ms(), off_min),
            format.ext()
        )),
    };
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| io_message(&format!("Could not create {}", dir.display()), &e))?;
    }
    std::fs::write(
        &target,
        export::render(&entries, format, off_min, with_original),
    )
    .map_err(|e| io_message(&format!("Could not write {}", target.display()), &e))?;
    Ok(json!({ "path": target.to_string_lossy(), "count": entries.len(), "format": format.ext() }))
}

fn list(s: &Store, args: &Value) -> Value {
    let limit = (args["limit"].as_u64().unwrap_or(PAGE as u64) as usize).clamp(1, PAGE_MAX);
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let (total, entries) = s.page(text(args, "query"), offset, limit);
    // The status is derived, never stored: the list adds it for the window.
    let entries: Vec<Value> = entries
        .iter()
        .filter_map(|e| {
            let mut v = serde_json::to_value(e).ok()?;
            let st = e.status();
            v["status"] = json!({ "tone": st.tone, "label": st.label, "why": st.why });
            Some(v)
        })
        .collect();
    json!({ "total": total, "entries": entries, "unsaved": s.unsaved(), "loading": s.loading() })
}

/// The protocol of one take as a history entry; `None` for a take without text
/// (too short, silence, a failed microphone). The final text is what was
/// pasted, else what the rules left, else Whisper's own.
fn entry_from(d: &Dictation) -> Option<store::Entry> {
    let text = [&d.text, &d.cleaned, &d.raw]
        .into_iter()
        .flatten()
        .find(|t| !t.trim().is_empty())?
        .clone();
    Some(store::Entry {
        at_ms: d.at_ms,
        duration_ms: d.take_ms,
        language: d.language.clone(),
        raw: d.raw.clone().unwrap_or_default(),
        cleaned: d.cleaned.clone(),
        text,
        stages: d
            .stages
            .iter()
            .map(|t| store::Stage {
                module: t.module.into(),
                outcome: t.outcome.into(),
                reason: t.reason.clone(),
                ms: t.ms.round() as u64,
                model: t.model.clone(),
                detail: t.detail.clone(),
                output: t.output.clone(),
            })
            .collect(),
        transcribe_ms: d.transcribe_ms,
        refine_ms: d.refine_ms,
        whisper_model: d.whisper_model.clone(),
        engine_restarts: d.engine_restarts,
        outcome: d.outcome.into(),
        reason: d.reason.clone(),
        ..store::Entry::default()
    })
}

impl Module for History {
    fn name(&self) -> &'static str {
        NAME
    }

    fn default_enabled(&self) -> bool {
        true
    }

    fn init(&self, ctx: &ModuleContext) -> Result<(), String> {
        let legacy = ctx.data_dir.join(LEGACY);
        let keep = config(ctx).retention_months;
        let s = Store::open(ctx.data_dir.join(DIR), &legacy, keep, now_ms())?;
        let more = s.loading();
        *store() = Some(s);
        if more {
            read_older_months();
        }
        Ok(())
    }

    fn window(&self) -> Option<WindowSpec> {
        Some(WindowSpec {
            title: "History",
            width: 1060.0,
            height: 720.0,
        })
    }

    fn on_event(&self, ctx: &ModuleContext, event: &Event) {
        let mut guard = store();
        let Some(s) = guard.as_mut() else { return };
        let entry = match event {
            Event::DictationDone(d) => entry_from(d),
            _ => None,
        };
        let writes = entry.is_some();
        let result = entry.map_or(Ok(()), |e| s.add(e));
        let clean = s.unsaved() == 0;
        drop(guard);
        if !writes {
            return;
        }
        // Say it once per failure streak; the section shows the count.
        match result {
            Err(e) if !FAILING.swap(true, Ordering::Relaxed) => {
                log::warn!("history: {e}");
                ctx.bus.publish(Event::Error {
                    stage: NAME.into(),
                    message: "The dictation could not be saved to the history file. It stays in the list and is saved with the next dictation.".into(),
                });
            }
            Err(_) => {}
            Ok(()) if clean => FAILING.store(false, Ordering::Relaxed),
            Ok(()) => {}
        }
    }

    fn command(&self, ctx: &ModuleContext, method: &str, args: Value) -> Result<Value, String> {
        let mut guard = store();
        let s = guard.as_mut().ok_or("history is not open")?;
        match method {
            "list" | "search" => Ok(list(s, &args)),
            "delete" => {
                let id = args["id"].as_u64().ok_or("delete: id missing")?;
                Ok(json!({ "deleted": s.delete(id)? }))
            }
            "clear" => Ok(json!({ "deleted": s.clear()? })),
            "delete_month" => Ok(json!({ "deleted": s.delete_month(text(&args, "month"))? })),
            "retention" => {
                let keep = args["months"].as_u64().ok_or("retention: months missing")? as u32;
                let gone = s.expired(keep, now_ms());
                let sure = args["confirm"] == true;
                if !gone.is_empty() && !sure {
                    return Ok(json!({ "applied": false, "expired": gone }));
                }
                ctx.settings
                    .edit_module(NAME, |_| Ok(((), json!({ "retention_months": keep }))))?;
                Ok(json!({ "applied": true, "removed": s.prune(keep, now_ms())? }))
            }
            "months" => {
                let months: Vec<Value> = s
                    .months()
                    .into_iter()
                    .map(|(month, count, bytes)| json!({ "month": month, "count": count, "bytes": bytes }))
                    .collect();
                Ok(json!({ "dir": s.dir().to_string_lossy(), "months": months }))
            }
            "import" => {
                let path = text(&args, "path").trim();
                if is_network(path) {
                    return Err(NETWORK_REFUSED.into());
                }
                let read =
                    std::fs::read(path).map_err(|e| io_message("Could not read the file", &e))?;
                let (items, skipped) = export::parse(&String::from_utf8_lossy(&read))?;
                let commit = args["commit"] == true;
                let r = s.import(items, (config(ctx).retention_months, now_ms()), commit)?;
                Ok(
                    json!({ "added": r.added, "duplicates": r.duplicates, "expired": r.expired, "skipped": skipped, "committed": commit }),
                )
            }
            "export" if s.loading() => {
                Err("History is still loading older dictations. Try again in a moment.".into())
            }
            "export" => {
                let path = Some(text(&args, "path").trim())
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned)
                    .or_else(|| config(ctx).export_dir.filter(|d| !d.trim().is_empty()))
                    .map(PathBuf::from);
                let off_min = args["tz_offset_min"].as_i64().unwrap_or(0).clamp(-840, 840) as i32;
                let range = Some(text(&args, "range")).filter(|r| !r.is_empty());
                let (from, to) = export::bounds(range.unwrap_or("all"), now_ms(), off_min)?;
                let entries: Vec<_> = s
                    .all()
                    .iter()
                    .filter(|e| e.at_ms >= from && e.at_ms < to)
                    .cloned()
                    .collect();
                drop(guard); // the file write needs no lock
                if entries.is_empty() {
                    return Err("No dictations in that range.".into());
                }
                let format = match text(&args, "format") {
                    "" => Format::parse(&config(ctx).export_format),
                    f => Format::parse(f),
                };
                let with_original = args["with_original"].as_bool().unwrap_or(true);
                export_to(ctx, (entries, format, with_original), path, off_min)
            }
            _ => Err(format!("{NAME}: unknown method '{method}'")),
        }
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        if let Some(s) = store().as_mut() {
            if let Err(e) = s.write_pending() {
                log::warn!("history: {e}; {} dictations not saved", s.unsaved());
            }
        }
        *store() = None;
        FAILING.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::dictation::StageTrace;
    use crate::core::events::EventBus;
    use crate::core::settings::{Settings, SettingsStore};
    use std::sync::Arc;

    /// The store is a process-wide static: tests that open it take turns.
    static TURN: Mutex<()> = Mutex::new(());

    fn ctx(name: &str, extra: Value) -> ModuleContext {
        let dir =
            std::env::temp_dir().join(format!("tfl-history-mod-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = json!({"enabled": true});
        m.as_object_mut()
            .unwrap()
            .extend(extra.as_object().cloned().unwrap_or_default());
        let mut s = Settings::default();
        s.modules.insert(NAME.into(), m);
        ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(s)),
            bus: Arc::new(EventBus::default()),
            data_dir: dir,
        }
    }

    const T: u64 = 1_795_264_215_000;

    /// A pasted dictation: Whisper said `raw`, the final text is `text`.
    fn done(n: u64, raw: &str, text: &str) -> Dictation {
        Dictation {
            id: Some(n),
            at_ms: T + n * 1000,
            take_ms: 1200,
            language: Some("de".into()),
            raw: Some(raw.into()),
            cleaned: Some(raw.into()),
            text: Some(text.into()),
            transcribe_ms: Some(300),
            whisper_model: Some("ggml-test.bin".into()),
            outcome: "pasted",
            ..Dictation::default()
        }
    }

    /// Wait until the older months are read (they are read in the background).
    fn settled(c: &ModuleContext) {
        for _ in 0..500 {
            if call(c, "list", Value::Null)["loading"] == false {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("history still loading");
    }

    fn feed(c: &ModuleContext, d: Dictation) {
        History.on_event(c, &Event::DictationDone(Box::new(d)));
    }

    fn call(ctx: &ModuleContext, m: &str, a: Value) -> Value {
        History.command(ctx, m, a).unwrap()
    }

    fn refinement(outcome: &'static str, reason: Option<&str>) -> StageTrace {
        StageTrace {
            module: "refinement",
            outcome,
            reason: reason.map(Into::into),
            ms: 412.4,
            model: Some("qwen.gguf".into()),
            output: (outcome == "rejected").then(|| "A rejected proposal.".into()),
            detail: Some("Wording (rewrite)".into()),
            silent: false,
        }
    }

    #[test]
    fn each_end_of_a_take_is_stored_or_not() {
        let _t = TURN.locked();
        let c = ctx("ends", json!({}));
        History.init(&c).unwrap();
        // pasted, refined
        let mut d = done(1, "ähm hallo welt", "Hallo Welt.");
        d.stages = vec![refinement("changed", None)];
        d.refine_ms = Some(412);
        feed(&c, d);
        // pasted, raw only
        feed(&c, done(2, "zwei", "Zwei."));
        // dropped with text: kept, marked
        let mut d = done(3, "Thank you.", "");
        d.text = None;
        d.outcome = "dropped";
        d.reason = Some("hallucination".into());
        feed(&c, d);
        // failed paste: text is there
        let mut d = done(4, "vier", "Vier.");
        d.outcome = "failed";
        d.reason = Some("paste: no target".into());
        d.engine_restarts = 1;
        feed(&c, d);
        // cancelled while it still had text
        let mut d = done(5, "fuenf", "Fuenf.");
        d.outcome = "cancelled";
        feed(&c, d);
        // no text at all: not kept (too short, silence, microphone failure)
        let mut d = Dictation {
            outcome: "dropped",
            reason: Some("too_short".into()),
            ..Dictation::default()
        };
        feed(&c, d.clone());
        d.raw = Some("  ".into());
        d.cleaned = Some(String::new());
        d.reason = Some("silence".into());
        feed(&c, d);

        let v = call(&c, "list", json!({}));
        assert_eq!(v["total"], 5);
        let e = &v["entries"];
        let status = |i: usize| e[i]["status"]["label"].as_str().unwrap().to_string();
        assert_eq!(status(4), "Refined");
        assert_eq!(status(3), "Raw only");
        assert_eq!(status(2), "Not pasted: hallucination");
        assert_eq!(status(1), "Not pasted");
        assert_eq!(e[1]["status"]["why"], "no target");
        assert_eq!(e[1]["engine_restarts"], 1);
        assert_eq!(status(0), "Not pasted: cancelled");
        assert_eq!(e[4]["status"]["tone"], "ok");
        assert_eq!(e[1]["status"]["tone"], "alert");
        // the whole protocol is in the entry
        let first = &e[4];
        assert_eq!(first["raw"], "ähm hallo welt");
        assert_eq!(first["text"], "Hallo Welt.");
        assert_eq!(first["transcribe_ms"], 300);
        assert_eq!(first["refine_ms"], 412);
        assert_eq!(first["whisper_model"], "ggml-test.bin");
        assert_eq!(first["duration_ms"], 1200);
        assert_eq!(first["stages"][0]["outcome"], "changed");
        assert_eq!(first["stages"][0]["ms"], 412);
        assert_eq!(first["stages"][0]["model"], "qwen.gguf");
        // a dropped take shows what Whisper said as its text
        assert_eq!(e[2]["text"], "Thank you.");
        assert_eq!(e[2]["pasted"], false);
        // survives a restart
        History.shutdown(&c);
        History.init(&c).unwrap();
        let v = call(&c, "list", json!({"limit": 2}));
        assert_eq!(v["total"], 5);
        assert_eq!(v["entries"][1]["status"]["label"], "Not pasted");
        History.shutdown(&c);
    }

    #[test]
    fn list_search_delete_clear() {
        let _t = TURN.locked();
        let c = ctx("flow", json!({}));
        History.init(&c).unwrap();
        feed(&c, done(1, "ähm hallo", "Hallo."));
        feed(&c, done(2, "zwei", "Zwei."));
        let v = call(&c, "list", json!({"limit": 1}));
        assert_eq!(v["total"], 2);
        assert_eq!(v["entries"][0]["text"], "Zwei.");
        let v = call(&c, "search", json!({"query": "HALLO"}));
        assert_eq!(v["total"], 1);
        let id = v["entries"][0]["id"].clone();
        assert_eq!(call(&c, "delete", json!({"id": id}))["deleted"], true);
        assert_eq!(call(&c, "clear", Value::Null)["deleted"], 1);
        assert_eq!(call(&c, "list", Value::Null)["total"], 0);
        History.shutdown(&c);
        assert!(History.command(&c, "list", Value::Null).is_err());
    }

    #[test]
    fn months_are_listed_and_one_can_be_deleted() {
        let _t = TURN.locked();
        let c = ctx("months", json!({}));
        History.init(&c).unwrap();
        let day = 86_400_000;
        for (n, age) in [(1, 70 * day), (2, 40 * day), (3, 0), (4, 0)] {
            let mut d = done(n, "r", &format!("t{n}"));
            d.at_ms = T - age;
            feed(&c, d);
        }
        let v = call(&c, "months", Value::Null);
        assert_eq!(
            PathBuf::from(v["dir"].as_str().unwrap()),
            c.data_dir.join(DIR)
        );
        let m = v["months"].as_array().unwrap();
        assert_eq!(m.len(), 3, "{v}");
        assert_eq!(m[0]["month"], store::month_of(T));
        assert_eq!(m[0]["count"], 2);
        assert!(m.iter().all(|x| x["bytes"].as_u64().unwrap() > 0));
        assert!(
            m[0]["month"].as_str() > m[2]["month"].as_str(),
            "newest first"
        );
        let oldest = m[2]["month"].as_str().unwrap().to_string();
        assert_eq!(
            call(&c, "delete_month", json!({"month": oldest}))["deleted"],
            1
        );
        assert_eq!(call(&c, "list", Value::Null)["total"], 3);
        assert_eq!(
            call(&c, "months", Value::Null)["months"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(History
            .command(&c, "delete_month", json!({"month": "../x"}))
            .is_err());
        assert!(History.command(&c, "delete_month", Value::Null).is_err());
        History.shutdown(&c);
    }

    #[test]
    fn export_by_range_format_and_original() {
        let _t = TURN.locked();
        let c = ctx("export", json!({"export_format": "txt"}));
        History.init(&c).unwrap();
        let now = now_ms();
        let day = 86_400_000;
        for (n, age) in [(5, 90 * day), (4, 20 * day), (3, 3 * day), (2, day), (1, 0)] {
            let mut d = done(n, &format!("roh {n}"), &format!("Text {n}"));
            d.at_ms = now - age - 60_000;
            feed(&c, d);
        }
        let dir = c.data_dir.join("out");
        let go = |range: &str, format: &str, orig: bool| {
            let r = History.command(
                &c,
                "export",
                json!({"path": dir.to_string_lossy(), "range": range, "format": format,
                       "with_original": orig, "tz_offset_min": 0}),
            );
            r.map(|v| {
                let p = PathBuf::from(v["path"].as_str().unwrap());
                assert!(
                    p.starts_with(&dir) && p.extension().unwrap() == format,
                    "{p:?}"
                );
                (
                    v["count"].as_u64().unwrap(),
                    std::fs::read_to_string(p).unwrap(),
                )
            })
        };
        // 'today' is a local day: at most the newest entry, never more than the last 24 hours
        let (n, _) = go("today", "md", true).unwrap_or((0, String::new()));
        assert!(n <= 1);
        assert_eq!(go("7d", "md", true).unwrap().0, 3);
        assert_eq!(go("30d", "md", true).unwrap().0, 4);
        assert_eq!(go("all", "md", true).unwrap().0, 5);
        assert!(go("yesterday", "md", true).map_or(true, |(n, _)| n <= 1));
        assert!(go("nope", "md", true).is_err());
        // formats and the original checkbox
        let (_, md) = go("all", "md", true).unwrap();
        assert!(md.contains("> Original: roh 5") && md.contains("## "));
        let (_, md) = go("all", "md", false).unwrap();
        assert!(!md.contains("Original"));
        let (_, txt) = go("all", "txt", true).unwrap();
        assert!(txt.contains("    Original: roh 1"));
        let (_, txt) = go("all", "txt", false).unwrap();
        assert!(txt.contains("Text 1") && !txt.contains("roh"));
        let (_, json) = go("all", "json", false).unwrap();
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            (v.as_array().unwrap().len(), v[0]["raw"].as_str()),
            (5, Some("roh 5"))
        );
        // an empty range says so and writes nothing
        let empty = c.data_dir.join("empty");
        let r = History.command(
            &c,
            "export",
            json!({"path": empty.to_string_lossy(), "range": "yesterday"}),
        );
        if let Err(e) = r {
            assert_eq!(e, "No dictations in that range.");
            assert!(!empty.exists());
        }
        History.shutdown(&c);
        // without a format the setting decides, a full file name is used as given
        let c = ctx("export-file", json!({"export_format": "json"}));
        History.init(&c).unwrap();
        feed(&c, done(1, "a", "b"));
        let f = c.data_dir.join("sub").join("mine.md");
        let v = call(&c, "export", json!({"path": f.to_string_lossy()}));
        assert_eq!(PathBuf::from(v["path"].as_str().unwrap()), f);
        assert!(std::fs::read_to_string(&f).unwrap().starts_with('[')); // the setting decides the format, not the extension
        History.shutdown(&c);
    }

    #[test]
    fn the_retention_comes_from_the_setting_and_an_old_cap_is_ignored() {
        let _t = TURN.locked();
        let day = 86_400_000;
        let old_entries = |c: &ModuleContext| {
            for (n, age) in [(1, 400 * day), (2, 130 * day), (3, 0)] {
                let mut d = done(n, "r", &format!("t{n}"));
                d.at_ms = now_ms() - age;
                feed(c, d);
            }
        };
        // default: 12 months; an old `max_entries` in the file does nothing
        let c = ctx("keep12", json!({"max_entries": 1}));
        History.init(&c).unwrap();
        old_entries(&c);
        assert_eq!(call(&c, "list", Value::Null)["total"], 3);
        History.shutdown(&c);
        History.init(&c).unwrap();
        settled(&c);
        assert_eq!(
            call(&c, "list", Value::Null)["total"],
            2,
            "the 400-day-old month goes at the start"
        );
        History.shutdown(&c);
        // forever keeps everything; 3 months keeps this month and 3 before: the 130-day-old one goes too
        let c = ctx("keep0", json!({"retention_months": 0}));
        History.init(&c).unwrap();
        old_entries(&c);
        History.shutdown(&c);
        History.init(&c).unwrap();
        settled(&c);
        assert_eq!(call(&c, "list", Value::Null)["total"], 3);
        History.shutdown(&c);
        let c = ctx("keep3", json!({"retention_months": 3}));
        History.init(&c).unwrap();
        old_entries(&c);
        History.shutdown(&c);
        History.init(&c).unwrap();
        settled(&c);
        assert_eq!(call(&c, "list", Value::Null)["total"], 1);
        History.shutdown(&c);
    }

    #[test]
    fn the_select_asks_before_it_removes_months_and_saves_the_choice() {
        let _t = TURN.locked();
        let day = 86_400_000;
        let c = ctx("select", json!({"retention_months": 0}));
        History.init(&c).unwrap();
        for (n, age) in [(1, 400 * day), (2, 130 * day), (3, 0)] {
            let mut d = done(n, "r", &format!("t{n}"));
            d.at_ms = now_ms() - age;
            feed(&c, d);
        }
        let saved = |c: &ModuleContext| {
            c.settings
                .get()
                .module_config::<Config>(NAME)
                .retention_months
        };
        // would remove two months (400 and 130 days old): nothing happens until it is confirmed
        let v = call(&c, "retention", json!({"months": 3}));
        assert_eq!(v["applied"], false);
        assert_eq!(v["expired"].as_array().unwrap().len(), 2, "{v}");
        assert_eq!(saved(&c), 0);
        assert_eq!(call(&c, "list", Value::Null)["total"], 3);
        // confirmed: saved, months removed
        let v = call(&c, "retention", json!({"months": 3, "confirm": true}));
        assert_eq!(v["applied"], true);
        assert_eq!(v["removed"].as_array().unwrap().len(), 2);
        assert_eq!(saved(&c), 3);
        assert_eq!(call(&c, "list", Value::Null)["total"], 1);
        // a change that removes nothing needs no confirmation (also: longer, forever)
        for keep in [12, 0, 3] {
            let v = call(&c, "retention", json!({"months": keep}));
            assert_eq!(v["applied"], true);
            assert_eq!(saved(&c), keep);
        }
        assert!(History.command(&c, "retention", Value::Null).is_err());
        History.shutdown(&c);
    }

    #[test]
    fn a_failed_write_is_reported_once_and_made_up_for() {
        let _t = TURN.locked();
        let c = ctx("unsaved", json!({}));
        let errors = Arc::new(Mutex::new(Vec::new()));
        let e2 = errors.clone();
        c.bus.subscribe(move |e| {
            if let Event::Error { stage, message } = e {
                e2.lock().unwrap().push((stage.clone(), message.clone()));
            }
        });
        History.init(&c).unwrap();
        feed(&c, done(1, "eins", "Eins."));
        // The file is not writable: a directory in its place.
        let file = store::month_file(&c.data_dir.join(DIR), &store::month_of(T));
        let kept = c.data_dir.join("kept.jsonl");
        std::fs::rename(&file, &kept).unwrap();
        std::fs::create_dir(&file).unwrap();
        feed(&c, done(2, "zwei", "Zwei."));
        feed(&c, done(3, "drei", "Drei."));
        {
            let seen = errors.lock().unwrap();
            assert_eq!(seen.len(), 1, "once per streak: {seen:?}");
            assert_eq!(seen[0].0, "history");
        }
        let v = call(&c, "list", Value::Null);
        assert_eq!(v["total"], 3, "the entries stay visible");
        assert_eq!(v["unsaved"], 2);
        // The disk is back: the next dictation writes the waiting ones first.
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&kept, &file).unwrap();
        feed(&c, done(4, "vier", "Vier."));
        assert_eq!(call(&c, "list", Value::Null)["unsaved"], 0);
        History.shutdown(&c);
        History.init(&c).unwrap();
        let v = call(&c, "list", json!({"limit": 10}));
        let texts: Vec<&str> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts, ["Vier.", "Drei.", "Zwei.", "Eins."], "nothing lost");
        // A new streak is reported again.
        std::fs::rename(&file, &kept).unwrap();
        std::fs::create_dir(&file).unwrap();
        feed(&c, done(5, "fünf", "Fünf."));
        assert_eq!(errors.lock().unwrap().len(), 2);
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&kept, &file).unwrap();
        History.shutdown(&c); // one last try: the file is writable again
        History.init(&c).unwrap();
        assert_eq!(call(&c, "list", Value::Null)["total"], 5);
        History.shutdown(&c);
    }

    #[test]
    fn a_rejected_proposal_is_kept_with_its_preset_and_old_lines_still_read() {
        let _t = TURN.locked();
        let c = ctx("rejected", json!({}));
        // a line of the first format and one of the second (no detail, no output)
        std::fs::write(
            c.data_dir.join(LEGACY),
            "{\"id\":1,\"text\":\"alt\",\"raw\":\"alt\",\"pasted\":true}\n\
             {\"id\":2,\"at_ms\":5,\"text\":\"neu\",\"outcome\":\"pasted\",\"stages\":[{\"module\":\"refinement\",\"outcome\":\"rejected\",\"reason\":\"x\",\"ms\":9}]}\n",
        )
        .unwrap();
        History.init(&c).unwrap();
        let mut d = done(3, "das ist ein test", "Das ist ein Test.");
        d.stages = vec![refinement("rejected", Some("translation suspected"))];
        feed(&c, d);
        let v = call(&c, "list", json!({}));
        let st = &v["entries"][0]["stages"][0];
        assert_eq!(st["output"], "A rejected proposal.");
        assert_eq!(st["detail"], "Wording (rewrite)");
        assert_eq!(v["entries"][0]["status"]["label"], "Raw pasted");
        assert_eq!(v["entries"][0]["status"]["tone"], "plain");
        assert_eq!(
            v["entries"][0]["status"]["why"],
            "refinement rejected (translation suspected)"
        );
        assert!(v["entries"][1]["stages"][0].get("output").is_none());
        assert_eq!(v["entries"][1]["engine_restarts"], 0);
        assert_eq!(v["total"], 3);
        // survives a restart
        History.shutdown(&c);
        History.init(&c).unwrap();
        let v = call(&c, "list", json!({}));
        assert_eq!(
            v["entries"][0]["stages"][0]["output"],
            "A rejected proposal."
        );
        History.shutdown(&c);
    }

    #[test]
    fn the_export_folder_is_the_remembered_one_and_errors_speak_english() {
        let _t = TURN.locked();
        let base = ctx("dir", json!({})).data_dir;
        let chosen = base.join("chosen");
        let c = ctx("dir", json!({"export_dir": chosen.to_string_lossy()}));
        History.init(&c).unwrap();
        feed(&c, done(1, "a", "b"));
        let v = call(&c, "export", json!({"format": "txt"}));
        assert!(PathBuf::from(v["path"].as_str().unwrap()).starts_with(&chosen));
        // a path given by the window wins over the remembered one
        let other = c.data_dir.join("other");
        let v = call(&c, "export", json!({"path": other.to_string_lossy()}));
        assert!(PathBuf::from(v["path"].as_str().unwrap()).starts_with(&other));
        // a folder that cannot be made: one English sentence, no system text
        let file = c.data_dir.join("a-file");
        std::fs::write(&file, "x").unwrap();
        let e = History
            .command(
                &c,
                "export",
                json!({"path": file.join("sub").to_string_lossy()}),
            )
            .unwrap_err();
        assert!(e.starts_with("Could not create "), "{e}");
        assert!(!e.contains("os error"), "{e}");
        History.shutdown(&c);
    }

    /// A network or device path is refused, whether the window sends it or it
    /// is the remembered folder; nothing is created or written there.
    #[test]
    fn an_export_never_goes_to_a_network_path() {
        let _t = TURN.locked();
        let c = ctx(
            "net",
            json!({"export_dir": r"\\localhost\no-such-share-tfl"}),
        );
        History.init(&c).unwrap();
        feed(&c, done(1, "a", "b"));
        for args in [
            json!({"path": r"\\localhost\no-such-share-tfl\h.txt"}),
            json!({"path": "//localhost/no-such-share-tfl"}),
            json!({"format": "txt"}), // the remembered folder
        ] {
            let e = History.command(&c, "export", args).unwrap_err();
            assert_eq!(e, NETWORK_REFUSED);
        }
        History.shutdown(&c);
    }

    /// Export in JSON, wipe, import it back: the same dictations. Counting first changes nothing, a second import adds
    /// nothing, and a file that is no export changes nothing.
    #[test]
    fn an_export_comes_back_by_import_and_a_broken_file_changes_nothing() {
        let _t = TURN.locked();
        let c = ctx("reimport", json!({}));
        History.init(&c).unwrap();
        for n in 1..=3 {
            feed(&c, done(n, "roh", &format!("Text {n}")));
        }
        let dir = c.data_dir.to_string_lossy().into_owned();
        let out = call(
            &c,
            "export",
            json!({"format": "json", "range": "all", "path": dir}),
        );
        let file = out["path"].as_str().unwrap().to_string();
        let texts = |c: &ModuleContext| -> Vec<String> {
            let l = call(c, "list", Value::Null);
            l["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["text"].as_str().unwrap().to_string())
                .collect()
        };
        let before = texts(&c);
        assert_eq!(call(&c, "clear", Value::Null)["deleted"], 3);
        assert!(texts(&c).is_empty());

        let look = call(&c, "import", json!({"path": file}));
        assert_eq!(
            (look["added"].as_u64(), look["committed"].as_bool()),
            (Some(3), Some(false))
        );
        assert!(texts(&c).is_empty(), "counting writes nothing");
        let done = call(&c, "import", json!({"path": file, "commit": true}));
        assert_eq!(
            (done["added"].as_u64(), done["duplicates"].as_u64()),
            (Some(3), Some(0))
        );
        assert_eq!(texts(&c), before);
        let again = call(&c, "import", json!({"path": file, "commit": true}));
        assert_eq!(
            (again["added"].as_u64(), again["duplicates"].as_u64()),
            (Some(0), Some(3))
        );
        assert_eq!(texts(&c), before, "no duplicates");

        for (name, body) in [
            ("broken.json", "{ not json"),
            ("object.json", "{\"a\": 1}"),
            ("empty.json", "[]"),
            ("other.json", "[{\"x\": 1}]"),
        ] {
            let bad = c.data_dir.join(name);
            std::fs::write(&bad, body).unwrap();
            let e = History
                .command(
                    &c,
                    "import",
                    json!({"path": bad.to_string_lossy(), "commit": true}),
                )
                .unwrap_err();
            assert!(e.starts_with("This "), "{e}");
        }
        assert_eq!(texts(&c), before, "broken files changed nothing");
        History.shutdown(&c);
        History.init(&c).unwrap();
        assert_eq!(texts(&c), before, "also after a restart");
        History.shutdown(&c);
    }

    #[test]
    fn the_module_names_its_window() {
        assert_eq!(History.window().unwrap().title, "History");
    }
}
