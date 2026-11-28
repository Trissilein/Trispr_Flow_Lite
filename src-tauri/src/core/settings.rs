//! Settings file: one JSON object, defaults only here. Loading is tolerant
//! (wrong type: default; unknown: dropped; broken file: `settings.json.bad`);
//! updates are strict. `modules.<name>` belongs to the module. Fields:
//! docs/ARCHITECTURE.md, "Settings".

use crate::core::Lock;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

pub const SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicMode {
    /// Mode A: stream stays open, ring buffer gives pre-roll.
    AlwaysOpen,
    PushToTalk,
}

/// Colour scheme of the windows; the frontend applies it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Seconds a dictation may wait for a text field; anything else becomes 10.
pub const PASTE_WAITS_S: [u32; 4] = [5, 10, 20, 30];

/// Microphone boost range in dB, whole steps.
pub const MIC_GAIN_DB: std::ops::RangeInclusive<i32> = -12..=24;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema: u32,
    pub hotkey_ptt: String,
    pub hotkey_toggle: String,
    /// Pastes the last dictation where the focus is now (also what was held back: no text field).
    pub hotkey_paste_last: String,
    /// A dictation that found no text field waits for the next one that gets focus and pastes there.
    pub paste_on_focus: bool,
    /// How long it waits: one of `PASTE_WAITS_S`.
    pub paste_wait_s: u32,
    pub mic_mode: MicMode,
    pub preroll_ms: u32,
    pub grace_ms: u32,
    /// Part of the device name; `None` = Windows default input.
    pub input_device: Option<String>,
    pub mic_gain_db: i32,
    pub language: String,
    pub engine_dir: Option<String>,
    pub model_path: Option<String>,
    pub engine_idle_timeout_s: u32,
    pub max_take_s: u32,
    pub accent_color: String,
    pub theme: Theme,
    pub autostart: bool,
    pub first_run_done: bool,
    pub modules: BTreeMap<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            // The old app uses Ctrl+Shift+Space and Ctrl+Shift+M; both apps run side by side.
            // Ctrl+Alt+Space was taken by another program on the home PC (2026-11-21).
            hotkey_ptt: "Ctrl+Alt+D".into(),
            hotkey_toggle: "Ctrl+Alt+Shift+D".into(),
            hotkey_paste_last: "Ctrl+Alt+V".into(),
            paste_on_focus: false,
            paste_wait_s: 10,
            mic_mode: MicMode::AlwaysOpen,
            preroll_ms: 1500,
            grace_ms: 300,
            input_device: None,
            mic_gain_db: 0,
            language: "auto".into(),
            engine_dir: None,
            model_path: None,
            engine_idle_timeout_s: 300,
            // A forgotten toggle must not record for hours; 5 min is about 58 MB.
            max_take_s: 300,
            accent_color: "#17bedb".into(),
            theme: Theme::System,
            autostart: false,
            first_run_done: false,
            modules: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Clamp numbers into sane ranges. Called after every load and update.
    pub fn normalize(&mut self) {
        self.schema = SCHEMA;
        self.preroll_ms = self.preroll_ms.min(5000);
        self.grace_ms = self.grace_ms.min(2000);
        self.engine_idle_timeout_s = self.engine_idle_timeout_s.clamp(10, 86_400);
        self.max_take_s = self.max_take_s.clamp(10, 3600);
        if !PASTE_WAITS_S.contains(&self.paste_wait_s) {
            self.paste_wait_s = 10;
        }
        self.mic_gain_db = self
            .mic_gain_db
            .clamp(*MIC_GAIN_DB.start(), *MIC_GAIN_DB.end());
        if self.language.trim().is_empty() {
            self.language = "auto".into();
        }
        self.input_device.take_if(|d| d.trim().is_empty());
    }

    /// `update_settings`: every `modules.<name>` is an object and its
    /// `enabled` a boolean; `Err(field path)`.
    pub fn check_modules(&self) -> Result<(), String> {
        for (name, value) in &self.modules {
            let Some(obj) = value.as_object() else {
                return Err(format!("modules.{name}"));
            };
            if obj.get("enabled").is_some_and(|v| !v.is_boolean()) {
                return Err(format!("modules.{name}.enabled"));
            }
        }
        Ok(())
    }

    pub fn module_enabled(&self, name: &str, default: bool) -> bool {
        self.modules
            .get(name)
            .and_then(|m| m.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(default)
    }

    /// Typed view of a module's settings; missing or wrong fields: defaults.
    pub fn module_config<T: DeserializeOwned + Default + Serialize>(&self, name: &str) -> T {
        tolerant_from_value(T::default(), self.modules.get(name).unwrap_or(&Value::Null))
    }
}

/// Parse `input` over `base`, keeping every field of `input` that has a valid type.
pub fn tolerant_from_value<T: DeserializeOwned + Serialize>(base: T, input: &Value) -> T {
    let Some(obj) = input.as_object() else {
        return base;
    };
    let Ok(mut current) = serde_json::to_value(&base) else {
        return base;
    };
    for (key, value) in obj {
        let mut candidate = current.clone();
        if let Some(map) = candidate.as_object_mut() {
            map.insert(key.clone(), value.clone());
        }
        if serde_json::from_value::<T>(candidate.clone()).is_ok() {
            current = candidate;
        } else {
            log::warn!("settings: ignoring invalid value for '{key}'");
        }
    }
    serde_json::from_value(current).unwrap_or(base)
}

/// RFC 7396 JSON merge patch: objects merge, `null` deletes, everything else replaces.
pub fn merge_patch(target: &mut Value, patch: &Value) {
    let Some(patch_obj) = patch.as_object() else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let target_obj = target.as_object_mut().expect("object");
    for (key, value) in patch_obj {
        if value.is_null() {
            target_obj.remove(key);
        } else {
            merge_patch(target_obj.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}

pub struct SettingsStore {
    path: PathBuf,
    inner: RwLock<Settings>,
    writer: Mutex<()>,
}

impl SettingsStore {
    /// Load from disk; never fails. Writes the file back so it lists every field.
    pub fn load(path: PathBuf) -> Self {
        let store = Self::with(read_file(&path), path);
        let _ = store.save();
        store
    }

    /// `--setup`: reads the file and never writes it (not even the tidy-up of `load`); `patch_file` writes the one
    /// change. A missing or unreadable file gives the defaults in memory only.
    pub fn read_only(path: &Path) -> Self {
        let read = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| parse_tolerant(&t));
        Self::with(read.unwrap_or_default(), PathBuf::new())
    }

    /// In-memory store: tests and the self-test (never written to disk).
    pub fn in_memory(settings: Settings) -> Self {
        Self::with(settings, PathBuf::new())
    }

    fn with(settings: Settings, path: PathBuf) -> Self {
        Self {
            path,
            inner: RwLock::new(settings),
            writer: Mutex::new(()),
        }
    }

    pub fn get(&self) -> Settings {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Apply a merge patch strictly: a wrong type is an error, nothing changes.
    /// `validate` sees the candidate before it is stored.
    pub fn update(
        &self,
        patch: &Value,
        validate: impl FnOnce(&Settings) -> Result<(), String>,
    ) -> Result<Settings, String> {
        let _serial = self.write_lock();
        let next = self.preview(patch)?;
        validate(&next)?;
        self.commit(next.clone())?;
        Ok(next)
    }

    /// For a module: under the write lock, `f` reads the settings and returns
    /// its result and a patch for `modules.<name>`, which is then saved.
    pub fn edit_module<T>(
        &self,
        name: &str,
        f: impl FnOnce(&Settings) -> Result<(T, Value), String>,
    ) -> Result<T, String> {
        let _serial = self.write_lock();
        let (out, patch) = f(&self.get())?;
        self.commit(self.preview(&serde_json::json!({ "modules": { name: patch } }))?)?;
        Ok(out)
    }

    /// One writer at a time across `preview` and `commit`.
    pub fn write_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.writer.locked()
    }

    /// The settings a merge patch would give, strictly parsed and normalized.
    pub fn preview(&self, patch: &Value) -> Result<Settings, String> {
        let mut value = serde_json::to_value(self.get()).map_err(|e| e.to_string())?;
        merge_patch(&mut value, patch);
        let mut next: Settings =
            serde_json::from_value(value).map_err(|e| format!("invalid settings: {e}"))?;
        next.normalize();
        Ok(next)
    }

    /// File first, then memory: a failed write keeps both at the old values.
    pub fn commit(&self, next: Settings) -> Result<(), String> {
        self.write_file(&next)?;
        *self.inner.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }

    /// Insert `modules.<name>.enabled` when missing, so the file shows every module.
    pub fn ensure_module(&self, name: &str, default_enabled: bool) {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let entry = guard.modules.entry(name.into()).or_insert(Value::Null);
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        if !entry["enabled"].is_boolean() {
            entry["enabled"] = default_enabled.into();
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.write_file(&self.get())
    }

    fn write_file(&self, settings: &Settings) -> Result<(), String> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
        write_atomic(&self.path, &text)
    }
}

/// Temp file, then rename: a failure leaves the old file.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let cause = |e: std::io::Error| {
        log::warn!("settings: cannot write {}: {e}", path.display());
        crate::core::errors::io_reason(&e).to_string()
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(cause)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(cause)?;
    std::fs::rename(&tmp, path).map_err(cause)
}

/// Merge `patch` into the JSON object in `path` and write it back: every other key stays as it is, also one this
/// version does not know. A file that is not a JSON object is never overwritten; a missing one is created holding
/// only the patch (not the defaults).
pub fn patch_file(path: &Path, patch: &Value) -> Result<(), String> {
    let mut value = match std::fs::read_to_string(path) {
        Ok(t) => serde_json::from_str::<Value>(&t)
            .ok()
            .filter(Value::is_object)
            .ok_or("settings.json is not readable; it was left as it is")?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(e) => return Err(crate::core::errors::io_reason(&e).to_string()),
    };
    merge_patch(&mut value, patch);
    write_atomic(
        path,
        &serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?,
    )
}

/// Settings export: the whole file as written now, in `dir`. Returns the new file.
pub fn export_to(settings: &Settings, dir: &Path) -> Result<PathBuf, String> {
    let file = dir.join(format!(
        "trispr-flow-lite-settings-{}.json",
        crate::core::guard::stamp(crate::core::unix_ms())
    ));
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    write_atomic(&file, &text)?;
    Ok(file)
}

/// A settings export, checked strictly: (the JSON as a merge patch, the typed settings, a sentence of what is in it).
/// `Err`: one sentence; nothing is read into the app. Folders and files that do not exist on this PC are left out of
/// the patch (the engine folder of another PC must not block the rest); the count is the last number.
pub fn read_export(path: &Path) -> Result<(Value, Settings, String, usize), String> {
    const NOT_OURS: &str = "This is not a Trispr Flow Lite settings file.";
    if std::fs::metadata(path)
        .map_err(|e| crate::core::errors::io_reason(&e).to_string())?
        .len()
        > 2_000_000
    {
        return Err(NOT_OURS.into());
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| crate::core::errors::io_reason(&e).to_string())?;
    let mut value: Value = serde_json::from_str(&text).map_err(|_| NOT_OURS.to_string())?;
    let ours = value["hotkey_ptt"].is_string() && value["modules"].is_object();
    if !ours {
        return Err(NOT_OURS.into());
    }
    let mut settings: Settings = serde_json::from_value(value.clone())
        .map_err(|e| format!("A setting in this file is invalid: {e}"))?;
    settings.normalize();
    settings
        .check_modules()
        .map_err(|f| format!("A setting in this file is invalid: {f}"))?;
    let lists: Vec<String> = settings
        .modules
        .iter()
        .flat_map(|(m, v)| {
            v.as_object()
                .into_iter()
                .flatten()
                .map(move |(k, v)| (m, k, v))
        })
        .filter_map(|(m, k, v)| {
            v.as_array()
                .filter(|a| !a.is_empty())
                .map(|a| format!("{m} {k}: {}", a.len()))
        })
        .collect();
    let summary = format!(
        "{} modules{}{}",
        settings.modules.len(),
        if lists.is_empty() { "" } else { ", " },
        lists.join(", ")
    );
    let skipped = drop_missing_paths(&mut value);
    Ok((value, settings, summary, skipped))
}

/// Remove every `*_dir` / `*_path` string (top level and per module) that names nothing on this PC; how many.
fn drop_missing_paths(value: &mut Value) -> usize {
    fn scrub(obj: &mut Map<String, Value>) -> usize {
        let gone: Vec<String> = obj
            .iter()
            .filter(|(k, v)| {
                (k.ends_with("_dir") || k.ends_with("_path"))
                    && v.as_str()
                        .is_some_and(|p| !p.trim().is_empty() && !Path::new(p).exists())
            })
            .map(|(k, _)| k.clone())
            .collect();
        gone.iter().for_each(|k| drop(obj.remove(k)));
        gone.len()
    }
    let Some(obj) = value.as_object_mut() else {
        return 0;
    };
    let mut n = scrub(obj);
    for m in obj
        .get_mut("modules")
        .and_then(Value::as_object_mut)
        .into_iter()
        .flat_map(|m| m.values_mut())
    {
        n += m.as_object_mut().map_or(0, scrub);
    }
    n
}

fn read_file(path: &Path) -> Settings {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Settings::default();
    };
    parse_tolerant(&text).unwrap_or_else(|| {
        let bad = path.with_extension("json.bad");
        log::warn!("settings: unreadable file, kept as {}", bad.display());
        let _ = std::fs::rename(path, bad);
        Settings::default()
    })
}

/// `None` only when the text is not a JSON object at all.
pub fn parse_tolerant(text: &str) -> Option<Settings> {
    let value: Value = serde_json::from_str(text).ok()?;
    if !value.is_object() {
        return None;
    }
    let mut settings = tolerant_from_value(Settings::default(), &value);
    settings.normalize();
    Some(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A file that cannot be written gives an English cause, not the
    /// system's (German) text, and changes nothing.
    #[test]
    fn write_failure_is_reported_in_english() {
        let dir = std::env::temp_dir().join(format!("tfl-set-w-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("file");
        std::fs::write(&blocker, b"x").unwrap();
        // The parent "folder" is a file: Windows refuses to create it.
        let store = SettingsStore::load(blocker.join("settings.json"));
        let e = store
            .update(&serde_json::json!({"grace_ms": 400}), |_| Ok(()))
            .unwrap_err();
        assert!(e.is_ascii() && e.len() < 40, "{e}");
        assert_eq!(store.get().grace_ms, Settings::default().grace_ms);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn defaults_round_trip() {
        let s = Settings::default();
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(parse_tolerant(&text).unwrap(), s);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let s = parse_tolerant(r#"{"grace_ms": 100}"#).unwrap();
        assert_eq!(s.grace_ms, 100);
        assert_eq!(s.preroll_ms, Settings::default().preroll_ms);
    }

    #[test]
    fn wrong_type_keeps_default_and_other_fields() {
        let s = parse_tolerant(r#"{"grace_ms": "loud", "preroll_ms": 900, "mic_mode": "nope"}"#)
            .unwrap();
        assert_eq!(s.grace_ms, 300);
        assert_eq!(s.preroll_ms, 900);
        assert_eq!(s.mic_mode, MicMode::AlwaysOpen);
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let s = parse_tolerant(r#"{"ollama_everything": true, "language": "de"}"#).unwrap();
        assert_eq!(s.language, "de");
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(parse_tolerant("not json").is_none());
        assert!(parse_tolerant("[1,2]").is_none());
    }

    #[test]
    fn values_are_clamped() {
        let s = parse_tolerant(r#"{"preroll_ms": 99999, "engine_idle_timeout_s": 1}"#).unwrap();
        assert_eq!(s.preroll_ms, 5000);
        assert_eq!(s.engine_idle_timeout_s, 10);
    }

    #[test]
    fn paste_wait_defaults_and_is_validated() {
        assert_eq!(Settings::default().paste_wait_s, 10);
        // An old file has no key; a stranger value falls back.
        assert_eq!(
            parse_tolerant(r#"{"grace_ms": 100}"#).unwrap().paste_wait_s,
            10
        );
        assert_eq!(
            parse_tolerant(r#"{"paste_wait_s": 30}"#)
                .unwrap()
                .paste_wait_s,
            30
        );
        assert_eq!(
            parse_tolerant(r#"{"paste_wait_s": 7}"#)
                .unwrap()
                .paste_wait_s,
            10
        );
        assert_eq!(
            parse_tolerant(r#"{"paste_wait_s": "x"}"#)
                .unwrap()
                .paste_wait_s,
            10
        );
        let store = SettingsStore::in_memory(Settings::default());
        assert_eq!(
            store
                .preview(&json!({"paste_wait_s": 5}))
                .unwrap()
                .paste_wait_s,
            5
        );
        assert_eq!(
            store
                .preview(&json!({"paste_wait_s": 99}))
                .unwrap()
                .paste_wait_s,
            10
        );
    }

    #[test]
    fn theme_and_mic_gain_are_validated() {
        let s = Settings::default();
        assert_eq!((s.theme, s.mic_gain_db), (Theme::System, 0));
        let store = SettingsStore::in_memory(s);
        assert!(store.preview(&json!({"theme": "blue"})).is_err());
        assert!(store.preview(&json!({"mic_gain_db": 3.5})).is_err());
        let s = store
            .preview(&json!({"theme": "dark", "mic_gain_db": 99}))
            .unwrap();
        assert_eq!((s.theme, s.mic_gain_db), (Theme::Dark, 24));
        assert_eq!(
            store
                .preview(&json!({"mic_gain_db": -40}))
                .unwrap()
                .mic_gain_db,
            -12
        );
        // A broken file value falls back to the default.
        assert_eq!(
            parse_tolerant(r#"{"theme": 3}"#).unwrap().theme,
            Theme::System
        );
    }

    #[test]
    fn merge_patch_rfc7396() {
        let mut v = json!({"a": 1, "m": {"x": {"enabled": true, "k": 1}}});
        merge_patch(&mut v, &json!({"a": null, "m": {"x": {"k": 2}}, "b": "n"}));
        assert_eq!(v, json!({"m": {"x": {"enabled": true, "k": 2}}, "b": "n"}));
    }

    #[test]
    fn update_is_strict_and_validated() {
        let store = SettingsStore::in_memory(Settings::default());
        assert!(store.update(&json!({"grace_ms": "x"}), |_| Ok(())).is_err());
        assert!(store
            .update(&json!({"grace_ms": 10}), |_| Err("no".into()))
            .is_err());
        assert_eq!(store.get().grace_ms, 300);
        let s = store.update(&json!({"grace_ms": 10}), |_| Ok(())).unwrap();
        assert_eq!(s.grace_ms, 10);
    }

    #[test]
    fn module_settings() {
        let store = SettingsStore::in_memory(Settings::default());
        store.ensure_module("overlay", true);
        store.ensure_module("refinement", false);
        let s = store.get();
        assert!(s.module_enabled("overlay", false));
        assert!(!s.module_enabled("refinement", true));
        assert!(s.module_enabled("missing", true));
        store
            .update(&json!({"modules": {"overlay": {"enabled": false}}}), |_| {
                Ok(())
            })
            .unwrap();
        assert!(!store.get().module_enabled("overlay", true));
        // ensure_module never overwrites a stored choice
        store.ensure_module("overlay", true);
        assert!(!store.get().module_enabled("overlay", true));
    }

    #[derive(Default, Serialize, Deserialize, PartialEq, Debug)]
    #[serde(default)]
    struct Cfg {
        enabled: bool,
        x: i32,
    }

    #[test]
    fn module_config_is_tolerant() {
        let mut s = Settings::default();
        s.modules
            .insert("m".into(), json!({"enabled": true, "x": "bad"}));
        assert_eq!(
            s.module_config::<Cfg>("m"),
            Cfg {
                enabled: true,
                x: 0
            }
        );
    }

    #[test]
    fn failed_write_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("tfl-settings-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The parent "folder" is a file: every write fails.
        std::fs::write(dir.join("blocker"), b"x").unwrap();
        let store = SettingsStore {
            path: dir.join("blocker").join("settings.json"),
            inner: RwLock::new(Settings::default()),
            writer: Mutex::new(()),
        };
        assert!(store.update(&json!({"grace_ms": 10}), |_| Ok(())).is_err());
        assert_eq!(
            store.get().grace_ms,
            300,
            "memory must stay in step with the file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn module_enabled_must_be_a_bool() {
        let store = SettingsStore::in_memory(Settings::default());
        let bad = store
            .preview(&json!({"modules": {"vad": {"enabled": "x"}}}))
            .unwrap();
        assert_eq!(bad.check_modules(), Err("modules.vad.enabled".into()));
        let bad = store.preview(&json!({"modules": {"vad": 3}})).unwrap();
        assert_eq!(bad.check_modules(), Err("modules.vad".into()));
        let good = store
            .preview(&json!({"modules": {"vad": {"enabled": true, "sensitivity": 3}}}))
            .unwrap();
        assert_eq!(good.check_modules(), Ok(()));
    }

    #[test]
    fn preview_changes_nothing() {
        let store = SettingsStore::in_memory(Settings::default());
        let next = store.preview(&json!({"max_take_s": 99999})).unwrap();
        assert_eq!(next.max_take_s, 3600);
        assert_eq!(store.get().max_take_s, 300);
    }

    #[test]
    fn file_round_trip_and_bad_file() {
        let dir = std::env::temp_dir().join(format!("tfl-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{broken").unwrap();
        let store = SettingsStore::load(path.clone());
        assert_eq!(store.get(), Settings::default());
        assert!(dir.join("settings.json.bad").exists());
        store
            .update(&json!({"language": "de"}), |_| Ok(()))
            .unwrap();
        let again = SettingsStore::load(path);
        assert_eq!(again.get().language, "de");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tfl-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// `read_only` never writes (not even a missing file); `patch_file` changes one key and keeps the rest, also
    /// keys it does not know; a file that is no JSON object is never overwritten.
    #[test]
    fn read_only_and_patch_file_touch_only_what_they_must() {
        let d = tmp("patch");
        let file = d.join("settings.json");
        let _ = SettingsStore::read_only(&file);
        assert!(!file.exists(), "reading a missing file writes nothing");
        let text = r#"{"language":"de","modules":{"vocab":{"terms":["a","b"]},"new_one":{"k":1}}}"#;
        std::fs::write(&file, text).unwrap();
        assert_eq!(SettingsStore::read_only(&file).get().language, "de");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            text,
            "read_only left the file as it was"
        );
        patch_file(
            &file,
            &json!({"modules": {"updater": {"models_dir": r"D:\m"}}}),
        )
        .unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["modules"]["vocab"]["terms"], json!(["a", "b"]));
        assert_eq!(v["modules"]["new_one"], json!({"k": 1}));
        assert_eq!(v["modules"]["updater"]["models_dir"], r"D:\m");
        std::fs::write(&file, "{broken").unwrap();
        assert!(patch_file(&file, &json!({"a": 1})).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{broken");
    }

    /// Export, read back: the same settings, vocabulary included; the summary names what is inside; a path of another
    /// PC is left out of the patch. A file that is not an export is refused and nothing is read into the app.
    #[test]
    fn an_export_reads_back_the_same_and_a_broken_file_is_refused() {
        let d = tmp("export");
        let mut s = Settings {
            language: "de".into(),
            ..Settings::default()
        };
        s.modules.insert(
            "vocab".into(),
            json!({"enabled": true, "terms": ["Tauri", "Whisper"], "rules": []}),
        );
        s.modules.insert(
            "updater".into(),
            json!({"enabled": true, "models_dir": r"Z:\not\on\this\pc"}),
        );
        let file = export_to(&s, &d).unwrap();
        assert!(file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("trispr-flow-lite-settings-"));
        let (patch, typed, summary, skipped) = read_export(&file).unwrap();
        assert_eq!(typed, s);
        assert_eq!(summary, "2 modules, vocab terms: 2");
        assert_eq!(skipped, 1);
        assert!(
            patch["modules"]["updater"].get("models_dir").is_none(),
            "the folder of another PC is not imported"
        );
        assert_eq!(
            patch["modules"]["vocab"]["terms"],
            json!(["Tauri", "Whisper"])
        );
        for (name, body) in [
            ("a.json", "{ not json"),
            ("b.json", "[1,2]"),
            ("c.json", r#"{"hotkey_ptt": 5, "modules": {}}"#),
            ("d.json", r#"{"hotkey_ptt": "Ctrl+D", "modules": {"x": 3}}"#),
            (
                "e.json",
                r#"{"hotkey_ptt": "Ctrl+D", "modules": {}, "grace_ms": "soon"}"#,
            ),
        ] {
            let bad = d.join(name);
            std::fs::write(&bad, body).unwrap();
            assert!(read_export(&bad).is_err(), "{name}");
        }
    }
}
