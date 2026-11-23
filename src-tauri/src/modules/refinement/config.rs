//! Settings of the refinement module (`modules.refinement`): which preset is
//! active, the user's own presets, the deadlines, and where the runtime and
//! the model are found. The presets themselves are in `presets`.

use super::presets::{self, Kind, Preset};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Dev defaults of the build PC, only with the `dev-paths` feature (see
/// Cargo.toml) and never in tests, which see what an installer build sees;
/// without them the updater's installed paths or the user's own.
#[cfg(all(feature = "dev-paths", not(test)))]
const DEV_SERVER_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../spikes/llama/server");
#[cfg(all(feature = "dev-paths", not(test)))]
const DEV_MODEL: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../spikes/llama/models/Qwen3.5-4B-Q4_K_M.gguf"
);
#[cfg(not(all(feature = "dev-paths", not(test))))]
const DEV_SERVER_DIR: &str = "";
#[cfg(not(all(feature = "dev-paths", not(test))))]
const DEV_MODEL: &str = "";

pub const MIN_DEADLINE_MS: u64 = 500;
pub const MAX_DEADLINE_MS: u64 = 15_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Folder that holds `llama-server.exe`. None = development default.
    pub server_dir: Option<String>,
    /// GGUF model file. None = development default.
    pub model_path: Option<String>,
    /// Id of the active preset: a built-in one or one of `presets`. An id
    /// that is gone (a deleted preset) means `minimal`.
    pub preset: String,
    /// The user's own and the imported presets.
    pub presets: Vec<Preset>,
    /// The old app's five presets were put into `presets` (`presets::seed`);
    /// from then on a deleted one stays deleted.
    pub legacy_seeded: bool,
    /// Time a clean preset may take before the raw text is pasted.
    ///
    /// 2.5 s: a warm Qwen3.5-4B answers a 50 word dictation in well under a
    /// second (see docs/TECH-CHECK.md T4), so 2.5 s leaves room for a long
    /// take and a busy GPU, while a miss still costs less than a breath.
    pub deadline_ms: u64,
    /// The same for a rewrite preset, which writes more text (see docs/TECH-CHECK.md).
    pub rewrite_deadline_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server_dir: None,
            model_path: None,
            preset: presets::DEFAULT_ID.into(),
            presets: Vec::new(),
            legacy_seeded: false,
            deadline_ms: 2500,
            rewrite_deadline_ms: 6000,
        }
    }
}

impl Config {
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms.clamp(MIN_DEADLINE_MS, MAX_DEADLINE_MS)
    }

    pub fn rewrite_deadline_ms(&self) -> u64 {
        self.rewrite_deadline_ms
            .clamp(MIN_DEADLINE_MS, MAX_DEADLINE_MS)
    }

    /// Bring settings of an older version up to date: the old app's presets
    /// become the user's own (once). Pure: `mod.rs` stores the result when it
    /// differs from the file.
    pub fn migrate(&mut self) {
        if !self.legacy_seeded {
            presets::seed(&mut self.presets, None);
            // A full list takes none of them, but the one in use must not be lost.
            if presets::find(&self.presets, &self.preset).is_none() {
                presets::seed(&mut self.presets, Some(&self.preset));
            }
            self.legacy_seeded = true;
        }
    }

    /// The preset that runs now.
    pub fn active(&self) -> Preset {
        presets::find(&self.presets, &self.preset)
            .or_else(|| presets::find(&self.presets, presets::DEFAULT_ID))
            .expect("the default preset is built in")
    }

    /// Deadline for the active preset.
    pub fn active_deadline_ms(&self) -> u64 {
        match self.active().kind {
            Kind::Clean | Kind::Grammar => self.deadline_ms(),
            Kind::Rewrite => self.rewrite_deadline_ms(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    pub exe: PathBuf,
    pub model: PathBuf,
}

/// Env (`TFL_REFINE_DIR`, `TFL_REFINE_MODEL`; dev builds only, `core::dev_env`) beats settings beats the dev default.
pub fn resolve_paths(c: &Config) -> Paths {
    let pick = |env: &str, setting: &Option<String>, dev: &str| -> PathBuf {
        crate::core::dev_env(env)
            .or_else(|| setting.clone().filter(|v| !v.trim().is_empty()))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(dev))
    };
    Paths {
        exe: pick("TFL_REFINE_DIR", &c.server_dir, DEV_SERVER_DIR).join("llama-server.exe"),
        model: pick("TFL_REFINE_MODEL", &c.model_path, DEV_MODEL),
    }
}

/// One clear sentence when something is missing.
pub fn check_paths(p: &Paths) -> Result<(), String> {
    if !p.exe.is_file() {
        return Err(format!(
            "Refinement runtime not found at {}. Set server_dir in the refinement settings.",
            p.exe.display()
        ));
    }
    if !p.model.is_file() {
        return Err(format!(
            "Refinement model not found at {}. Set model_path in the refinement settings.",
            p.model.display()
        ));
    }
    Ok(())
}

/// Answer budget for one text. A clean answer is never longer than the input,
/// so about one token per 3 characters plus headroom is enough; a rewrite may
/// write more than it was given (a spec, a prompt), but not without limit.
pub fn max_tokens(text: &str, kind: Kind) -> u32 {
    let chars = text.chars().count();
    match kind {
        Kind::Clean | Kind::Grammar => ((chars / 2) as u32 + 64).min(1536),
        Kind::Rewrite => ((chars * 3 / 4) as u32 + 256).min(1536),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::Settings;
    use presets::{Origin, PROMPT_COPY_WORDS, PROMPT_MINIMAL};
    use serde_json::json;

    fn mine(id: &str, kind: Kind) -> Preset {
        Preset {
            id: id.into(),
            name: format!("Name {id}"),
            prompt: format!("Prompt {id}"),
            kind,
            origin: Origin::User,
        }
    }

    #[test]
    fn prompt_choice() {
        let mut c = Config::default();
        assert_eq!(c.active().prompt, PROMPT_MINIMAL);
        c.preset = "copy_words".into();
        assert_eq!(c.active().prompt, PROMPT_COPY_WORDS);
        c.presets.push(mine("user-1", Kind::Rewrite));
        c.preset = "user-1".into();
        assert_eq!(c.active().prompt, "Prompt user-1");
        assert_eq!(c.active().kind, Kind::Rewrite);
        // a deleted preset falls back to the default instead of failing
        c.preset = "gone".into();
        assert_eq!(c.active().id, "minimal");
        // the old app's presets are the user's own now: "summary" still resolves
        c.migrate();
        c.preset = "summary".into();
        assert_eq!(c.active().origin, presets::Origin::User);
        assert!(c.legacy_seeded);
        // migrating twice changes nothing
        let once = c.clone();
        c.migrate();
        assert_eq!(c, once);
    }

    /// 40 own presets and an old preset in use: the migration must not mark
    /// itself done and leave the active one on Minimal.
    #[test]
    fn a_full_list_still_keeps_the_active_old_preset() {
        let mut c = Config {
            presets: (0..presets::MAX_PRESETS)
                .map(|n| mine(&format!("u{n}"), Kind::Clean))
                .collect(),
            preset: "summary".into(),
            ..Config::default()
        };
        c.migrate();
        assert!(c.legacy_seeded);
        assert_eq!(c.active().id, "summary");
        assert_eq!(c.active().kind, Kind::Rewrite);
        // stored and read back (the settings read sanitizes): still there
        presets::sanitize(&mut c.presets);
        assert_eq!(c.active().id, "summary");
        assert!(c
            .presets
            .iter()
            .all(|p| p.id.starts_with('u') || p.id == "summary"));
        assert_eq!(c.presets.len(), presets::MAX_PRESETS + 1);
    }

    #[test]
    fn the_deadline_follows_the_kind_and_is_clamped() {
        let mut c = Config::default();
        c.migrate();
        assert_eq!(c.active_deadline_ms(), 2500);
        c.preset = "summary".into();
        assert_eq!(c.active_deadline_ms(), c.rewrite_deadline_ms());
        assert!(c.rewrite_deadline_ms() > c.deadline_ms());
        c.deadline_ms = 5;
        c.rewrite_deadline_ms = 10_000_000;
        assert_eq!(c.deadline_ms(), MIN_DEADLINE_MS);
        assert_eq!(c.rewrite_deadline_ms(), MAX_DEADLINE_MS);
    }

    #[test]
    fn settings_round_trip_and_tolerance() {
        let mut s = Settings::default();
        s.modules.insert(
            "refinement".into(),
            json!({"enabled": true, "preset": "copy_words", "deadline_ms": "oops",
                   "presets": [{"id": "user-1", "name": "A", "prompt": "p", "kind": "rewrite", "origin": "imported"}]}),
        );
        let c: Config = s.module_config("refinement");
        assert_eq!(c.preset, "copy_words");
        assert_eq!(c.deadline_ms, 2500, "wrong type keeps the default");
        assert_eq!(c.presets[0].kind, Kind::Rewrite);
        assert_eq!(c.presets[0].origin, Origin::Imported);
        let none: Config = Settings::default().module_config("refinement");
        assert_eq!(none, Config::default());
        // a file written before presets existed: "preset" was an enum name
        let mut old = Settings::default();
        old.modules.insert(
            "refinement".into(),
            json!({"enabled": true, "preset": "minimal"}),
        );
        let c: Config = old.module_config("refinement");
        assert_eq!((c.preset.as_str(), c.presets.len()), ("minimal", 0));
        // a damaged list is dropped as a whole, the rest stays
        let mut bad = Settings::default();
        bad.modules.insert(
            "refinement".into(),
            json!({"enabled": true, "preset": "summary", "presets": "oops"}),
        );
        let c: Config = bad.module_config("refinement");
        assert_eq!((c.preset.as_str(), c.presets.len()), ("summary", 0));
    }

    #[test]
    fn missing_runtime_and_model_give_clear_messages() {
        let c = Config {
            server_dir: Some(r"Z:\nope".into()),
            ..Config::default()
        };
        if std::env::var_os("TFL_REFINE_DIR").is_none() {
            let e = check_paths(&resolve_paths(&c)).unwrap_err();
            assert!(e.starts_with("Refinement runtime not found at Z:"), "{e}");
        }
        let exe = std::env::current_exe().unwrap();
        let p = Paths {
            exe: exe.clone(),
            model: PathBuf::from(r"Z:\nope\m.gguf"),
        };
        assert!(check_paths(&p)
            .unwrap_err()
            .starts_with("Refinement model not found"));
    }

    #[test]
    fn token_budget_scales_and_caps() {
        assert_eq!(max_tokens("", Kind::Clean), 64);
        assert_eq!(max_tokens(&"a".repeat(400), Kind::Clean), 264);
        assert_eq!(max_tokens(&"a".repeat(100_000), Kind::Clean), 1536);
        // a rewrite gets room to write more than it was given
        assert_eq!(max_tokens(&"a".repeat(400), Kind::Rewrite), 556);
        assert!(max_tokens("kurz", Kind::Rewrite) > max_tokens("kurz", Kind::Clean));
        assert_eq!(max_tokens(&"a".repeat(100_000), Kind::Rewrite), 1536);
    }
}
