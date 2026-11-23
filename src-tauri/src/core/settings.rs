//! Settings file: one JSON object, defaults only here in Rust.
//!
//! Loading is tolerant: a field with a wrong type falls back to its default,
//! unknown fields are dropped, a broken file is kept as `settings.json.bad`.
//! Module settings live under `modules.<name>` and are owned by the module.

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
    /// Mode B: stream opens on key press.
    PushToTalk,
}

/// Colour scheme of the windows; the frontend applies it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// Follow the Windows setting.
    #[default]
    System,
    Light,
    Dark,
}

/// Microphone boost range in dB, whole steps.
pub const MIC_GAIN_DB: std::ops::RangeInclusive<i32> = -12..=24;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema: u32,
    pub hotkey_ptt: String,
    pub hotkey_toggle: String,
    pub mic_mode: MicMode,
    pub preroll_ms: u32,
    pub grace_ms: u32,
    /// Part of the device name; `None` = Windows default input.
    pub input_device: Option<String>,
    /// Input boost in dB (`MIC_GAIN_DB`), applied before everything else.
    pub mic_gain_db: i32,
    /// Whisper language code or "auto".
    pub language: String,
    /// `None` = development default (see `engine::resolve_paths`).
    pub engine_dir: Option<String>,
    pub model_path: Option<String>,
    pub engine_idle_timeout_s: u32,
    /// Longest take; a take that reaches it ends as if the key was released.
    pub max_take_s: u32,
    pub accent_color: String,
    pub theme: Theme,
    /// Start with Windows (per-user Run entry).
    pub autostart: bool,
    /// The first-run card was finished. Until then the settings window opens
    /// by itself at app start.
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
            mic_mode: MicMode::AlwaysOpen,
            preroll_ms: 1500,
            grace_ms: 300,
            input_device: None,
            mic_gain_db: 0,
            language: "auto".into(),
            engine_dir: None,
            model_path: None,
            engine_idle_timeout_s: 300,
            // A forgotten toggle must not record for hours: 5 min is far above a
            // dictation (whisper handles it in about 1 s) and holds about 58 MB
            // of 48 kHz audio.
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
        self.mic_gain_db = self
            .mic_gain_db
            .clamp(*MIC_GAIN_DB.start(), *MIC_GAIN_DB.end());
        if self.language.trim().is_empty() {
            self.language = "auto".into();
        }
        if let Some(d) = &self.input_device {
            if d.trim().is_empty() {
                self.input_device = None;
            }
        }
    }

    /// Strict check for `update_settings`: every `modules.<name>` is an
    /// object and its `enabled`, when present, is true or false. Returns the
    /// field path that is wrong. (Loading stays tolerant.)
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

    /// Typed view of a module's settings (for modules, from wave 2 on); missing or wrong fields take the type's defaults.
    #[allow(dead_code)]
    pub fn module_config<T: DeserializeOwned + Default + Serialize>(&self, name: &str) -> T {
        match self.modules.get(name) {
            Some(v) => tolerant_from_value(T::default(), v),
            None => T::default(),
        }
    }
}

/// Parse `input` over `base`, keeping every field of `input` that has a valid type.
pub fn tolerant_from_value<T: DeserializeOwned + Serialize>(base: T, input: &Value) -> T {
    let Some(obj) = input.as_object() else {
        return base;
    };
    let mut current = match serde_json::to_value(&base) {
        Ok(v) => v,
        Err(_) => return base,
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
        let settings = read_file(&path);
        let store = Self {
            path,
            inner: RwLock::new(settings),
            writer: Mutex::new(()),
        };
        if let Err(e) = store.save() {
            log::warn!("settings: cannot write {}: {e}", store.path.display());
        }
        store
    }

    /// In-memory store: tests and the self-test (never written to disk).
    pub fn in_memory(settings: Settings) -> Self {
        Self {
            path: PathBuf::new(),
            inner: RwLock::new(settings),
            writer: Mutex::new(()),
        }
    }

    pub fn get(&self) -> Settings {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Apply a merge patch strictly: a wrong type is an error, nothing changes.
    /// `validate` sees the candidate before it is stored.
    #[allow(dead_code)] // used by modules (overlay position, refinement)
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

    /// One writer at a time across `preview` and `commit`.
    pub fn write_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The settings a merge patch would give, strictly parsed and normalized.
    /// Changes nothing.
    pub fn preview(&self, patch: &Value) -> Result<Settings, String> {
        let mut value = serde_json::to_value(self.get()).map_err(|e| e.to_string())?;
        merge_patch(&mut value, patch);
        let mut next: Settings =
            serde_json::from_value(value).map_err(|e| format!("invalid settings: {e}"))?;
        next.normalize();
        Ok(next)
    }

    /// Write the file first, then take the new values. A failed write keeps
    /// memory and file in step (both old).
    pub fn commit(&self, next: Settings) -> Result<(), String> {
        self.write_file(&next)?;
        *self.inner.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }

    /// Insert `modules.<name>.enabled` when missing, so the file shows every module.
    pub fn ensure_module(&self, name: &str, default_enabled: bool) {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let entry = guard
            .modules
            .entry(name.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let obj = entry.as_object_mut().expect("object");
        if !obj.get("enabled").is_some_and(Value::is_boolean) {
            obj.insert("enabled".into(), Value::Bool(default_enabled));
        }
    }

    pub fn save(&self) -> Result<(), String> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        self.write_file(&self.get())
    }

    fn write_file(&self, settings: &Settings) -> Result<(), String> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
        // The cause in English for the window; the system text only to the log.
        let cause = |e: std::io::Error| {
            log::warn!("settings: cannot write {}: {e}", self.path.display());
            crate::core::errors::io_reason(&e).to_string()
        };
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(cause)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(cause)?;
        std::fs::rename(&tmp, &self.path).map_err(cause)
    }
}

fn read_file(path: &Path) -> Settings {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return Settings::default(),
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
    let value = migrate(value);
    let mut settings = tolerant_from_value(Settings::default(), &value);
    settings.normalize();
    Some(settings)
}

/// Schema migrations. Schema 1 is the first; later versions add steps here.
fn migrate(mut value: Value) -> Value {
    // 0.2.0: the first-run marker moves from the settings window's makeshift
    // `modules.settings_window.first_run_done` to its own field.
    let old = value
        .pointer("/modules/settings_window/first_run_done")
        .and_then(Value::as_bool);
    if let (Some(done), Some(obj)) = (old, value.as_object_mut()) {
        obj.entry("first_run_done").or_insert(Value::Bool(done));
        if let Some(m) = obj.get_mut("modules").and_then(Value::as_object_mut) {
            m.remove("settings_window");
        }
    }
    value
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
    fn old_first_run_marker_is_taken_over() {
        let s = parse_tolerant(
            r#"{"modules": {"settings_window": {"first_run_done": true}, "vad": {"enabled": false}}}"#,
        )
        .unwrap();
        assert!(s.first_run_done);
        assert!(!s.modules.contains_key("settings_window"));
        assert!(s.modules.contains_key("vad"));
        assert!(!parse_tolerant("{}").unwrap().first_run_done);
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
}
