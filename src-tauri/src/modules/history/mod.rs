//! History: every finished dictation, kept on this PC in `history.jsonl`
//! under the data folder (see `store`). Default ON. Disk work runs on the
//! module's own event thread, never on the pipeline.
//!
//! `module_call` methods: `list`, `search`, `delete`, `clear`, `export`, `copy`.

mod export;
mod store;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use export::Format;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use store::{Store, DEFAULT_CAP, FILE};

const NAME: &str = "history";
const PAGE: usize = 50;
const PAGE_MAX: usize = 200;

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Config {
    enabled: bool,
    /// `txt`, `md` or `json`.
    export_format: String,
    /// Oldest entries fall out beyond this. Not in the UI.
    max_entries: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            export_format: "md".into(),
            max_entries: DEFAULT_CAP,
        }
    }
}

fn config(ctx: &ModuleContext) -> Config {
    let mut c: Config = ctx.settings.get().module_config(NAME);
    c.max_entries = c.max_entries.clamp(10, 100_000);
    c
}

/// `Module` has no per-instance state in the registry, so the open file lives here.
static STORE: Mutex<Option<Store>> = Mutex::new(None);
/// The last write failed (and was reported): the next failure stays quiet.
static FAILING: AtomicBool = AtomicBool::new(false);

fn store() -> MutexGuard<'static, Option<Store>> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct History;

fn num(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(Value::as_u64)
}

fn text<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Write the export. `path` may be a directory or a file; none = Documents.
fn export_to(
    ctx: &ModuleContext,
    entries: &[store::Entry],
    path: Option<PathBuf>,
    off_min: i32,
) -> Result<Value, String> {
    let format = Format::parse(&config(ctx).export_format);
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
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(&target, export::render(entries, format, off_min))
        .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    Ok(json!({ "path": target.to_string_lossy(), "count": entries.len(), "format": format.ext() }))
}

fn list(s: &Store, args: &Value) -> Value {
    let limit = (num(args, "limit").unwrap_or(PAGE as u64) as usize).clamp(1, PAGE_MAX);
    let offset = num(args, "offset").unwrap_or(0) as usize;
    let (total, entries) = s.page(text(args, "query"), offset, limit);
    json!({ "total": total, "entries": entries, "unsaved": s.unsaved() })
}

impl Module for History {
    fn name(&self) -> &'static str {
        NAME
    }

    fn default_enabled(&self) -> bool {
        true
    }

    fn init(&self, ctx: &ModuleContext) -> Result<(), String> {
        let s = Store::open(ctx.data_dir.join(FILE), config(ctx).max_entries)?;
        *store() = Some(s);
        Ok(())
    }

    fn on_event(&self, ctx: &ModuleContext, event: &Event) {
        let mut guard = store();
        let Some(s) = guard.as_mut() else { return };
        let writes = matches!(event, Event::TextReady { .. } | Event::Pasted { .. });
        let result = match event {
            Event::TextReady {
                raw,
                text,
                id,
                duration_ms,
                language,
                at_ms,
            } if !text.trim().is_empty() => s.add(
                *id,
                *at_ms,
                *duration_ms,
                language.clone(),
                raw.clone(),
                text.clone(),
            ),
            Event::Pasted { .. } => s.mark_pasted(),
            Event::SettingsChanged => {
                s.set_cap(config(ctx).max_entries);
                Ok(())
            }
            _ => Ok(()),
        };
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
                let id = num(&args, "id").ok_or("delete: id missing")?;
                let deleted = s.delete(id)?;
                Ok(json!({ "deleted": deleted, "total": s.len() }))
            }
            "clear" => Ok(json!({ "deleted": s.clear()? })),
            "copy" => {
                let id = num(&args, "id").ok_or("copy: id missing")?;
                let e = s.get(id).ok_or("entry not found")?;
                let t = if text(&args, "field") == "raw" {
                    &e.raw
                } else {
                    &e.text
                };
                Ok(json!({ "text": t }))
            }
            "export" => {
                let path = Some(text(&args, "path").trim())
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from);
                let off = args
                    .get("tz_offset_min")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let entries = s.all().to_vec();
                drop(guard); // the file write needs no lock
                export_to(ctx, &entries, path, off.clamp(-14 * 60, 14 * 60) as i32)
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

    fn ready(id: u64, raw: &str, text: &str) -> Event {
        Event::TextReady {
            raw: raw.into(),
            text: text.into(),
            id,
            duration_ms: 1200,
            language: None,
            at_ms: 1_795_264_215_000 + id,
        }
    }

    fn call(ctx: &ModuleContext, m: &str, a: Value) -> Value {
        History.command(ctx, m, a).unwrap()
    }

    #[test]
    fn dictations_are_stored_listed_and_marked_pasted() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let c = ctx("flow", json!({}));
        History.init(&c).unwrap();
        History.on_event(&c, &ready(1, "ähm hallo", "Hallo."));
        History.on_event(
            &c,
            &Event::Pasted {
                chars: 6,
                id: 1,
                target: None,
            },
        );
        History.on_event(&c, &ready(2, "zwei", "Zwei."));
        History.on_event(&c, &ready(3, "  ", "  ")); // empty text: not kept
        let v = call(&c, "list", json!({"limit": 1}));
        assert_eq!(v["total"], 2);
        assert_eq!(v["entries"][0]["text"], "Zwei.");
        assert_eq!(v["entries"][0]["pasted"], false);
        let v = call(&c, "search", json!({"query": "HALLO"}));
        assert_eq!(v["total"], 1);
        assert_eq!(v["entries"][0]["pasted"], true);
        let id = v["entries"][0]["id"].clone();
        assert_eq!(call(&c, "copy", json!({"id": id}))["text"], "Hallo.");
        assert_eq!(
            call(&c, "copy", json!({"id": id, "field": "raw"}))["text"],
            "ähm hallo"
        );
        assert_eq!(call(&c, "delete", json!({"id": id}))["total"], 1);
        assert!(History.command(&c, "copy", json!({"id": id})).is_err());
        assert_eq!(call(&c, "clear", Value::Null)["deleted"], 1);
        assert_eq!(call(&c, "list", Value::Null)["total"], 0);
        History.shutdown(&c);
        assert!(History.command(&c, "list", Value::Null).is_err());
    }

    #[test]
    fn export_uses_the_setting_and_a_given_path() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        for (fmt, marker) in [
            ("txt", "[2026-11-21 14:30 +02:00] Text"),
            ("md", "## 2026-11-21 14:30 +02:00"),
            ("json", "\"time\""),
        ] {
            let c = ctx(&format!("export-{fmt}"), json!({"export_format": fmt}));
            History.init(&c).unwrap();
            History.on_event(&c, &ready(0, "roh", "Text"));
            let dir = c.data_dir.join("out");
            let v = call(
                &c,
                "export",
                json!({"path": dir.to_string_lossy(), "tz_offset_min": 120}),
            );
            let p = PathBuf::from(v["path"].as_str().unwrap());
            assert!(
                p.starts_with(&dir) && p.extension().unwrap() == fmt,
                "{p:?}"
            );
            assert!(
                std::fs::read_to_string(&p).unwrap().contains(marker),
                "{fmt}"
            );
            assert_eq!(v["count"], 1);
            History.shutdown(&c);
        }
        // a full file name is used as given
        let c = ctx("export-file", json!({}));
        History.init(&c).unwrap();
        History.on_event(&c, &ready(1, "a", "b"));
        let f = c.data_dir.join("sub").join("mine.md");
        let v = call(&c, "export", json!({"path": f.to_string_lossy()}));
        assert_eq!(PathBuf::from(v["path"].as_str().unwrap()), f);
        assert!(f.is_file());
        History.shutdown(&c);
    }

    #[test]
    fn cap_comes_from_the_setting() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let c = ctx("cap", json!({"max_entries": 10}));
        History.init(&c).unwrap();
        for i in 1..=14 {
            History.on_event(&c, &ready(i, "r", &format!("t{i}")));
        }
        let v = call(&c, "list", json!({"limit": 500}));
        assert_eq!(v["total"], 10);
        assert_eq!(v["entries"][9]["text"], "t5");
        History.shutdown(&c);
    }

    #[test]
    fn a_failed_write_is_reported_once_and_made_up_for() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let c = ctx("unsaved", json!({}));
        let errors = Arc::new(Mutex::new(Vec::new()));
        let e2 = errors.clone();
        c.bus.subscribe(move |e| {
            if let Event::Error { stage, message } = e {
                e2.lock().unwrap().push((stage.clone(), message.clone()));
            }
        });
        History.init(&c).unwrap();
        History.on_event(&c, &ready(1, "eins", "Eins."));
        // The file is not writable: a directory in its place.
        let file = c.data_dir.join(FILE);
        let kept = c.data_dir.join("kept.jsonl");
        std::fs::rename(&file, &kept).unwrap();
        std::fs::create_dir(&file).unwrap();
        History.on_event(&c, &ready(2, "zwei", "Zwei."));
        History.on_event(&c, &ready(3, "drei", "Drei."));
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
        History.on_event(&c, &ready(4, "vier", "Vier."));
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
        History.on_event(&c, &ready(5, "fünf", "Fünf."));
        assert_eq!(errors.lock().unwrap().len(), 2);
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&kept, &file).unwrap();
        History.shutdown(&c); // one last try: the file is writable again
        History.init(&c).unwrap();
        assert_eq!(call(&c, "list", Value::Null)["total"], 5);
        History.shutdown(&c);
    }
}
