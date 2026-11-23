//! Import of refinement presets from the old Trispr Flow. Its settings file
//! sits at `%LOCALAPPDATA%\Trispr Flow\settings.json` (`TRISPR_DATA_DIR`
//! overrides the folder, as in the old app); the refinement part is the
//! object `ai_fallback`. Taken over:
//!
//! - `prompt_presets` (the user's own presets) as imported presets,
//! - `prompt_preset_overrides` (a built-in preset the user rewrote) as an
//!   imported preset of its own with a clear name; the built-in one here stays
//!   as it is,
//! - `custom_prompt` as one more preset, unless it is the old app's default
//!   sentence, which it fills in by itself,
//! - the active preset, only when it can be told which one it is.
//!
//! Imported presets are `rewrite`: a foreign prompt can do anything, so the
//! sense checks would only discard it. The user switches one to `clean`.
//! Importing again adds nothing twice: a preset is recognised by its id
//! (`tf-<old id>`) and by its prompt text.

use super::config::Config;
use super::presets::{self, Kind, Origin, Preset, KEEP_LANGUAGE};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// What the old app puts into `custom_prompt` while it is empty.
const OLD_DEFAULT_CUSTOM: &str = "Refine this voice transcription: fix punctuation, capitalization, and obvious errors. Keep the original meaning. Output only the refined text.";

/// The old app's settings file, when one exists. Asked at run time: a tool
/// process sees a virtualised AppData, the app sees the real one.
pub fn old_path() -> Option<PathBuf> {
    let dir = match std::env::var_os("TRISPR_DATA_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Trispr Flow"),
    };
    Some(dir.join("settings.json")).filter(|p| p.is_file())
}

#[derive(Debug, Default, PartialEq)]
pub struct Old {
    /// (old id, name, prompt)
    pub presets: Vec<(String, String, String)>,
    /// (built-in id, prompt)
    pub overrides: Vec<(String, String)>,
    pub custom: Option<String>,
    /// `active_prompt_preset_id`: "wording", "user:<id>", "custom" ...
    pub active: String,
    /// The old app added a "keep the language" line to its built-in presets.
    pub keep_language: bool,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// "My Preset!" -> "my-preset": the old app's id rule.
fn slug(id: &str) -> String {
    let s: String = id
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    s.trim_matches('-').to_string()
}

/// One English sentence for a file that cannot be read. The system's own text
/// follows the Windows language ("... os error 3" in German); it goes to the
/// log only.
pub fn read_error(kind: std::io::ErrorKind, path: &Path) -> String {
    use std::io::ErrorKind::*;
    let p = path.display();
    match kind {
        NotFound => format!("There is no file at {p}."),
        PermissionDenied => format!("No permission to read {p}."),
        InvalidData => format!("{p} is not valid JSON."),
        _ => format!("{p} could not be read."),
    }
}

pub fn read(path: &Path) -> Result<Old, String> {
    if path.is_dir() {
        return Err(format!(
            "{} is a folder. Choose the settings.json inside it.",
            path.display()
        ));
    }
    let file = std::fs::read_to_string(path).map_err(|e| {
        log::warn!("refinement import: {}: {e}", path.display());
        read_error(e.kind(), path)
    })?;
    let v: Value = serde_json::from_str(&file)
        .map_err(|_| format!("{} is not valid JSON.", path.display()))?;
    let ai = v
        .get("ai_fallback")
        .filter(|a| a.is_object())
        .ok_or_else(|| format!("{} is not a Trispr Flow settings file.", path.display()))?;
    let presets = ai
        .get("prompt_presets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let (id, name, prompt) = (slug(&text(p, "id")), text(p, "name"), text(p, "prompt"));
            (!id.is_empty() && !name.is_empty() && !prompt.is_empty()).then_some((id, name, prompt))
        })
        .collect();
    let mut overrides: Vec<(String, String)> = ai
        .get("prompt_preset_overrides")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| {
            let (k, prompt) = (k.trim().to_lowercase(), v.as_str()?.trim());
            (presets::legacy(&k).is_some() && !prompt.is_empty()).then(|| (k, prompt.to_string()))
        })
        .collect();
    // The file's key order is not guaranteed; the list here must not depend on it.
    overrides.sort_by_key(|(k, _)| presets::LEGACY.iter().position(|l| l.id == k));
    let custom =
        Some(text(ai, "custom_prompt")).filter(|c| !c.is_empty() && c != OLD_DEFAULT_CUSTOM);
    let active = Some(text(ai, "active_prompt_preset_id"))
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| text(ai, "prompt_profile"));
    Ok(Old {
        presets,
        overrides,
        custom,
        active: active.to_lowercase(),
        keep_language: ai
            .get("preserve_source_language")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    })
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Report {
    /// New presets.
    pub added: usize,
    /// Found again: imported before, or the same prompt is here already.
    pub present: usize,
    /// Prompts longer than a preset may be.
    pub skipped: usize,
    /// Name of the preset made active, when the old app's choice was clear.
    pub active: Option<String>,
}

/// Put one imported preset into the list unless it is there already. Returns
/// the id that stands for it, or None when its prompt is too long.
fn take(
    cfg: &mut Config,
    r: &mut Report,
    id: String,
    name: &str,
    prompt: &str,
) -> Result<Option<String>, String> {
    let prompt = prompt.trim();
    if cfg.presets.iter().any(|p| p.id == id) {
        r.present += 1;
        return Ok(Some(id));
    }
    if let Some(p) = cfg.presets.iter().find(|p| p.prompt.trim() == prompt) {
        r.present += 1;
        return Ok(Some(p.id.clone()));
    }
    if prompt.chars().count() > presets::MAX_PROMPT_CHARS {
        r.skipped += 1;
        return Ok(None);
    }
    if cfg.presets.len() >= presets::MAX_PRESETS {
        return Err("Too many presets. Delete some and import again.".into());
    }
    let name: String = name.chars().take(presets::MAX_NAME_CHARS).collect();
    cfg.presets.push(Preset {
        name: presets::free_name(&cfg.presets, &name),
        id: id.clone(),
        prompt: prompt.into(),
        kind: Kind::Rewrite,
        origin: Origin::Imported,
    });
    r.added += 1;
    Ok(Some(id))
}

/// Add what the old app had to `cfg`. Nothing is removed or changed.
pub fn merge(cfg: &mut Config, old: &Old) -> Result<Report, String> {
    let mut r = Report::default();
    let mut user = std::collections::HashMap::new();
    for (id, name, prompt) in &old.presets {
        if let Some(new) = take(cfg, &mut r, format!("tf-{id}"), name, prompt)? {
            user.insert(id.as_str(), new);
        }
    }
    let mut edited = std::collections::HashMap::new();
    for (id, prompt) in &old.overrides {
        let Some(b) = presets::legacy(id) else {
            continue;
        };
        if prompt == presets::factory_text(b) {
            continue; // saved without a change
        }
        // The old app added its language line to an override as well; so do we.
        let prompt = if old.keep_language && id != "llm_prompt" {
            format!("{prompt}\n\n{KEEP_LANGUAGE}")
        } else {
            prompt.clone()
        };
        let name = format!("{} (edited in Trispr Flow)", b.name);
        if let Some(new) = take(cfg, &mut r, format!("tf-override-{id}"), &name, &prompt)? {
            edited.insert(id.as_str(), new);
        }
    }
    let custom = match &old.custom {
        Some(c) => take(
            cfg,
            &mut r,
            "tf-custom".into(),
            "Custom prompt (Trispr Flow)",
            c,
        )?,
        None => None,
    };
    // The active preset, when it is clear which one it is.
    let active = match old.active.strip_prefix("user:") {
        Some(id) => user.get(slug(id).as_str()).cloned(),
        None if old.active == "custom" => custom,
        // The old app's own preset: ours has the same id (put back when deleted).
        None if presets::legacy(&old.active).is_some() => {
            presets::seed(&mut cfg.presets, Some(&old.active));
            Some(
                edited
                    .get(old.active.as_str())
                    .cloned()
                    .unwrap_or_else(|| old.active.clone()),
            )
        }
        None => None,
    };
    if let Some(p) = active.and_then(|id| presets::find(&cfg.presets, &id)) {
        cfg.preset = p.id;
        r.active = Some(p.name);
    }
    Ok(r)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    /// A settings file in the shape `ai_fallback/models.rs` of the old app
    /// writes: all fields of `AIFallbackSettings`, the custom prompt merged
    /// from the active user preset, other settings around it.
    pub fn old_file() -> Value {
        json!({
            "mode": "ptt",
            "hotkey_ptt": "Ctrl+Shift+Space",
            "vocab_terms": ["Codex"],
            "ai_fallback": {
                "enabled": true,
                "provider": "ollama",
                "preserve_source_language": true,
                "model": "gemma4:e4b",
                "temperature": 0.3,
                "max_tokens": 4000,
                "low_latency_mode": false,
                "prompt_profile": "custom",
                "custom_prompt_enabled": true,
                "custom_prompt": "Schreibe den Text als freundliche Mail an das Team.",
                "use_default_prompt": false,
                "prompt_presets": [
                    { "id": "team-mail", "name": "Team mail",
                      "prompt": "Schreibe den Text als freundliche Mail an das Team." },
                    { "id": "Standup Notes!", "name": "Standup notes",
                      "prompt": "Make short standup notes. Three bullets at most.",
                      "previous_prompt": "Older text" },
                    { "id": "", "name": "No id", "prompt": "x" },
                    { "id": "empty", "name": "No prompt", "prompt": "  " }
                ],
                "active_prompt_preset_id": "user:team-mail",
                "prompt_preset_overrides": {
                    "summary": "Fasse in genau zwei Sätzen zusammen.",
                    "wording": "Fix only the punctuation.",
                    "llm_prompt": "Write a prompt for a coding agent.",
                    "action_items": "  ",
                    "minimal": "not a preset of the old app"
                },
                "adaptive_num_ctx_tier": 1,
                "adaptive_num_predict_tiers": { "summary": 2 }
            },
            "providers": { "ollama": { "endpoint": "http://127.0.0.1:11434" } }
        })
    }

    pub fn write(name: &str, v: &Value) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "tfl-refine-import-{name}-{}.json",
            std::process::id()
        ));
        std::fs::write(&p, v.to_string()).unwrap();
        p
    }

    fn names(cfg: &Config) -> Vec<&str> {
        cfg.presets.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn reads_presets_overrides_custom_and_the_active_one() {
        let p = write("read", &old_file());
        let old = read(&p).unwrap();
        assert_eq!(
            old.presets,
            vec![
                (
                    "team-mail".into(),
                    "Team mail".into(),
                    "Schreibe den Text als freundliche Mail an das Team.".into()
                ),
                (
                    "standup-notes".into(),
                    "Standup notes".into(),
                    "Make short standup notes. Three bullets at most.".into()
                ),
            ],
            "ids follow the old app's rule, incomplete entries are dropped"
        );
        let mut keys: Vec<_> = old.overrides.iter().map(|(k, _)| k.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["llm_prompt", "summary", "wording"]);
        assert!(old.custom.is_some());
        assert_eq!(old.active, "user:team-mail");
        assert!(old.keep_language);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn the_old_default_sentence_is_not_a_custom_prompt() {
        let mut v = old_file();
        v["ai_fallback"]["custom_prompt"] = json!(OLD_DEFAULT_CUSTOM);
        let p = write("default", &v);
        assert_eq!(read(&p).unwrap().custom, None);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn imports_everything_as_rewrite_and_names_the_overrides() {
        let p = write("merge", &old_file());
        let mut cfg = Config::default();
        presets::seed(&mut cfg.presets, None);
        let r = merge(&mut cfg, &read(&p).unwrap()).unwrap();
        // 2 user presets + 3 overrides; the custom prompt is the active user preset's text
        assert_eq!((r.added, r.present, r.skipped), (5, 1, 0));
        cfg.presets.drain(..5); // the old app's own, here already
        assert!(cfg
            .presets
            .iter()
            .all(|p| p.kind == Kind::Rewrite && p.origin == Origin::Imported));
        assert_eq!(
            names(&cfg),
            [
                "Team mail",
                "Standup notes",
                "Wording (edited in Trispr Flow)",
                "Summary (edited in Trispr Flow)",
                "LLM prompt (edited in Trispr Flow)"
            ]
        );
        // the language line goes to an override, not to a user preset or llm_prompt
        let by_id = |id: &str| presets::find(&cfg.presets, id).unwrap().prompt;
        assert!(by_id("tf-override-summary").ends_with(KEEP_LANGUAGE));
        assert!(by_id("tf-override-summary").starts_with("Fasse in genau zwei Sätzen"));
        assert_eq!(
            by_id("tf-override-llm_prompt"),
            "Write a prompt for a coding agent."
        );
        assert_eq!(
            by_id("tf-team-mail"),
            "Schreibe den Text als freundliche Mail an das Team."
        );
        assert_eq!(r.active.as_deref(), Some("Team mail"));
        assert_eq!(cfg.preset, "tf-team-mail");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn a_second_import_adds_nothing() {
        let p = write("twice", &old_file());
        let old = read(&p).unwrap();
        let mut cfg = Config::default();
        merge(&mut cfg, &old).unwrap();
        let first = cfg.clone();
        let again = merge(&mut cfg, &old).unwrap();
        assert_eq!(again.added, 0);
        assert_eq!(
            again.present, 6,
            "5 by id and the custom prompt by its text"
        );
        assert_eq!(cfg, first, "nothing changed, nothing doubled");
        // also when the user renamed one in between: found by id, name stays
        cfg.presets[0].name = "Mine now".into();
        merge(&mut cfg, &old).unwrap();
        assert_eq!(cfg.presets.len(), 5);
        assert_eq!(cfg.presets[0].name, "Mine now");
        // ... and a preset that was only retyped by hand is found by its text
        let mut other = Config::default();
        other.presets.push(Preset {
            id: "user-1".into(),
            name: "Typed by hand".into(),
            prompt: "Make short standup notes. Three bullets at most.".into(),
            kind: Kind::Clean,
            origin: Origin::User,
        });
        merge(&mut other, &old).unwrap();
        assert_eq!(
            other
                .presets
                .iter()
                .filter(|p| p.prompt.starts_with("Make short"))
                .count(),
            1
        );
        assert_eq!(other.presets[0].kind, Kind::Clean, "yours is not changed");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn the_active_preset_is_set_only_when_it_is_clear() {
        let old = |active: &str| {
            let mut v = old_file();
            v["ai_fallback"]["active_prompt_preset_id"] = json!(active);
            v["ai_fallback"]["prompt_profile"] = json!(active);
            let p = write("active", &v);
            let o = read(&p).unwrap();
            let _ = std::fs::remove_file(p);
            o
        };
        let run = |active: &str| {
            let mut cfg = Config {
                preset: "copy_words".into(),
                ..Config::default()
            };
            let r = merge(&mut cfg, &old(active)).unwrap();
            (cfg.preset, r.active)
        };
        // a built-in preset of the old app: the same one here ...
        assert_eq!(
            run("action_items"),
            ("action_items".into(), Some("Action items".into()))
        );
        // ... unless the user rewrote it there: then the rewritten one
        assert_eq!(
            run("summary"),
            (
                "tf-override-summary".into(),
                Some("Summary (edited in Trispr Flow)".into())
            )
        );
        assert_eq!(run("user:Standup-Notes").0, "tf-standup-notes");
        assert_eq!(
            run("custom").0,
            "tf-team-mail",
            "the custom prompt is the same text"
        );
        // unknown, or a user preset that was not importable: nothing changes
        for unclear in ["", "user:gone", "something", "user:empty"] {
            assert_eq!(run(unclear), ("copy_words".into(), None), "{unclear:?}");
        }
    }

    #[test]
    fn a_file_without_anything_to_take_is_not_an_error() {
        let p = write(
            "empty",
            &json!({ "ai_fallback": { "active_prompt_preset_id": "wording" } }),
        );
        let mut cfg = Config::default();
        let r = merge(&mut cfg, &read(&p).unwrap()).unwrap();
        assert_eq!((r.added, r.present), (0, 0));
        assert_eq!(
            cfg.preset, "wording",
            "the old app's built-in choice still carries over"
        );
        assert_eq!(
            cfg.presets[0].id, "wording",
            "as the user's own, put back when it was deleted"
        );
        assert_eq!(cfg.presets[0].origin, Origin::User);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn unchanged_overrides_and_overlong_prompts_are_not_imported() {
        let mut v = old_file();
        let factory = presets::factory_text(presets::legacy("summary").unwrap()).to_string();
        v["ai_fallback"]["prompt_preset_overrides"] = json!({ "summary": factory });
        v["ai_fallback"]["prompt_presets"] = json!([{ "id": "huge", "name": "Huge", "prompt": "x".repeat(presets::MAX_PROMPT_CHARS + 1) }]);
        v["ai_fallback"]["custom_prompt"] = json!("");
        let p = write("skip", &v);
        let mut cfg = Config::default();
        let r = merge(&mut cfg, &read(&p).unwrap()).unwrap();
        assert_eq!((r.added, r.skipped), (0, 1));
        assert!(cfg.presets.is_empty());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn a_full_list_stops_the_import() {
        let p = write("full", &old_file());
        let mut cfg = Config::default();
        for n in 0..presets::MAX_PRESETS {
            cfg.presets.push(Preset {
                id: format!("u{n}"),
                name: format!("P{n}"),
                prompt: format!("prompt {n}"),
                ..Preset::default()
            });
        }
        assert!(merge(&mut cfg, &read(&p).unwrap()).is_err());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn wrong_files_give_a_clear_english_error_by_kind() {
        let p = write("foreign", &json!({ "theme": "dark" }));
        let name = p.display().to_string();
        assert_eq!(
            read(&p).unwrap_err(),
            format!("{name} is not a Trispr Flow settings file.")
        );
        std::fs::write(&p, "not json {").unwrap();
        assert_eq!(read(&p).unwrap_err(), format!("{name} is not valid JSON."));
        std::fs::write(&p, "").unwrap();
        assert_eq!(read(&p).unwrap_err(), format!("{name} is not valid JSON."));
        std::fs::write(&p, [0xff_u8, 0xfe, 0x00, 0x9c]).unwrap();
        assert_eq!(
            read(&p).unwrap_err(),
            format!("{name} is not valid JSON."),
            "no text at all"
        );
        let _ = std::fs::remove_file(&p);
        // a path that is not there: the system says it in the Windows language, we do not
        assert_eq!(
            read(&p).unwrap_err(),
            format!("There is no file at {name}.")
        );
        let dir = std::env::temp_dir();
        assert!(read(&dir).unwrap_err().contains("is a folder"));
        let p = write("array", &json!({ "ai_fallback": [1, 2] }));
        assert!(read(&p)
            .unwrap_err()
            .ends_with("is not a Trispr Flow settings file."));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn io_errors_are_named_by_kind_and_never_carry_the_system_text() {
        use std::io::ErrorKind::*;
        let p = Path::new("C:/x/settings.json");
        for (kind, text) in [
            (NotFound, "There is no file at C:/x/settings.json."),
            (
                PermissionDenied,
                "No permission to read C:/x/settings.json.",
            ),
            (InvalidData, "C:/x/settings.json is not valid JSON."),
            (TimedOut, "C:/x/settings.json could not be read."),
            (Other, "C:/x/settings.json could not be read."),
        ] {
            let msg = read_error(kind, p);
            assert_eq!(msg, text);
            assert!(msg.is_ascii() && !msg.contains("os error"), "{msg}");
        }
    }
}
