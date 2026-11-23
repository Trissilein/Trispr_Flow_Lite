//! One-time import from the old Trispr Flow. Its settings file sits at
//! `%LOCALAPPDATA%\Trispr Flow\settings.json` (`TRISPR_DATA_DIR` overrides the
//! folder, as in the old app). Taken over: `vocab_terms` and the find-replace
//! rules `postproc_custom_vocab` (heard -> correct), the rules only when the
//! old app had them switched on (`postproc_custom_vocab_enabled`). Pending
//! learned pairs (`edit_substitutions`) are left behind: mostly one-offs.

use super::words::{clean, Rule};
use crate::core::errors::io_message;
use serde_json::Value;
use std::path::{Path, PathBuf};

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
    pub terms: Vec<String>,
    pub rules: Vec<Rule>,
    /// Rules found but switched off in the old app, so not taken.
    pub rules_off: usize,
}

pub fn read(path: &Path) -> Result<Old, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| io_message(&path.display().to_string(), &e))?;
    let v: Value = serde_json::from_str(&text)
        .map_err(|_| format!("{} is not a settings file (no JSON)", path.display()))?;
    let (terms, rules) = (v.get("vocab_terms"), v.get("postproc_custom_vocab"));
    if terms.is_none() && rules.is_none() {
        return Err(format!(
            "{} holds no Trispr Flow vocabulary",
            path.display()
        ));
    }
    let mut old = Old {
        terms: terms
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(clean)
            .filter(|t| !t.is_empty())
            .collect(),
        ..Old::default()
    };
    let found: Vec<Rule> = rules
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(from, to)| {
            Some(Rule {
                from: clean(from),
                to: clean(to.as_str()?),
            })
        })
        .filter(|r| !r.from.is_empty() && !r.to.is_empty() && r.from != r.to)
        .collect();
    if v.get("postproc_custom_vocab_enabled")
        .and_then(Value::as_bool)
        == Some(false)
    {
        old.rules_off = found.len();
    } else {
        old.rules = found;
    }
    Ok(old)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(name: &str, v: &Value) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "tfl-vocab-import-{name}-{}.json",
            std::process::id()
        ));
        std::fs::write(&p, v.to_string()).unwrap();
        p
    }

    #[test]
    fn reads_terms_and_enabled_rules() {
        let p = file(
            "on",
            &json!({
                "postproc_custom_vocab_enabled": true,
                "postproc_custom_vocab": { "Kodex": "Codex", "Whats App": "WhatsUp", "same": "same", "bad": 3 },
                "vocab_terms": ["Codex", " Mem\nPalace ", "", 7],
                "edit_substitutions": [{ "from": "a", "to": "b", "count": 1, "promoted": false }],
                "hotkey_ptt": "Ctrl+Shift+Space"
            }),
        );
        let old = read(&p).unwrap();
        assert_eq!(old.terms, vec!["Codex", "Mem Palace"]);
        assert_eq!(old.rules.len(), 2);
        assert!(old.rules.contains(&Rule {
            from: "Kodex".into(),
            to: "Codex".into()
        }));
        assert_eq!(old.rules_off, 0);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn rules_switched_off_are_counted_not_taken() {
        let p = file(
            "off",
            &json!({
                "postproc_custom_vocab_enabled": false,
                "postproc_custom_vocab": { "Kodex": "Codex" },
                "vocab_terms": []
            }),
        );
        let old = read(&p).unwrap();
        assert_eq!((old.rules.len(), old.rules_off), (0, 1));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn wrong_files_give_a_clear_error() {
        let p = file("foreign", &json!({ "theme": "dark" }));
        assert!(read(&p).unwrap_err().contains("no Trispr Flow vocabulary"));
        std::fs::write(&p, "not json").unwrap();
        assert!(read(&p).unwrap_err().contains("no JSON"));
        let _ = std::fs::remove_file(&p);
        assert!(read(&p).is_err(), "missing file");
    }
}
