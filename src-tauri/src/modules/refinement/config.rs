//! Settings of the refinement module (`modules.refinement`): which preset is
//! active, the user's own presets, the deadlines, and where the runtime and
//! the model are found. The presets themselves are in `presets`.

use super::presets::{self, Kind, Preset};
use crate::core::paths::Source;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// Dev defaults of the build PC (runtime folder, model), only with the
/// `dev-paths` feature (see Cargo.toml) and never in tests, which see what an
/// installer build sees; without them the updater's installed paths or the
/// user's own. `None`, as in the engine: nothing relative is ever started.
#[cfg(all(feature = "dev-paths", not(test)))]
const DEV: Option<(&str, &str)> = Some((
    concat!(env!("CARGO_MANIFEST_DIR"), "/../spikes/llama/server"),
    concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../spikes/llama/models/Qwen3.5-4B-Q4_K_M.gguf"
    ),
));
#[cfg(not(all(feature = "dev-paths", not(test))))]
const DEV: Option<(&str, &str)> = None;

pub const MIN_DEADLINE_MS: u64 = 500;
pub const MAX_DEADLINE_MS: u64 = 15_000;
const MS_PER_CHAR: u64 = 6;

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
/// Nothing set: empty paths, never the relative `llama-server.exe` (which the
/// folder the app was started from could answer).
pub fn resolve_paths(c: &Config) -> Paths {
    resolve_sources(c).0
}

/// `resolve_paths` and where the runtime folder and the model come from.
pub fn resolve_sources(c: &Config) -> (Paths, Source, Source) {
    let pick = |env: &str, setting: &Option<String>, dev: Option<&str>| -> (PathBuf, Source) {
        if let Some(p) = crate::core::dev_env(env) {
            return (p.into(), Source::Dev);
        }
        match setting.clone().filter(|v| !v.trim().is_empty()) {
            Some(p) => (p.into(), Source::Own),
            None => (dev.map(PathBuf::from).unwrap_or_default(), Source::Dev),
        }
    };
    let (dir, dir_src) = pick("TFL_REFINE_DIR", &c.server_dir, DEV.map(|d| d.0));
    let (model, model_src) = pick("TFL_REFINE_MODEL", &c.model_path, DEV.map(|d| d.1));
    let exe = if dir.as_os_str().is_empty() {
        dir
    } else {
        dir.join("llama-server.exe")
    };
    (Paths { exe, model }, dir_src, model_src)
}

/// One clear sentence when something is missing.
pub fn check_paths(p: &Paths) -> Result<(), String> {
    // An empty path (nothing set or installed) names no place.
    let at = |p: &PathBuf| match p.as_os_str().is_empty() {
        true => String::new(),
        false => format!(" at {}", p.display()),
    };
    if !p.exe.is_file() {
        return Err(format!(
            "Refinement is not set up yet (runtime missing{}). It downloads on the Setup page.",
            at(&p.exe)
        ));
    }
    if !p.model.is_file() {
        return Err(format!(
            "Refinement is not set up yet (model missing{}). It downloads on the Setup page.",
            at(&p.model)
        ));
    }
    Ok(())
}

/// The answer grows with the input, so the wait does too: `base` covers the fixed
/// cost, each character adds its share (about 5 ms at 65 tokens/s on a laptop GPU).
pub fn deadline_for(base: Duration, text: &str) -> Duration {
    let extra = Duration::from_millis(text.chars().count() as u64 * MS_PER_CHAR);
    (base + extra).min(Duration::from_millis(MAX_DEADLINE_MS).max(base))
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
    #[test]
    fn a_long_text_waits_longer_up_to_the_cap() {
        let ms = |base, chars: usize| {
            super::deadline_for(super::Duration::from_millis(base), &"a".repeat(chars)).as_millis()
        };
        assert_eq!(ms(2500, 0), 2500);
        assert_eq!(ms(2500, 1000), 8500);
        assert_eq!(ms(2500, 6000), 15_000);
    }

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
    }

    #[test]
    fn the_deadline_follows_the_kind_and_is_clamped() {
        let mut c = Config::default();
        assert_eq!(c.active_deadline_ms(), 2500);
        c.presets.push(mine("summary", Kind::Rewrite));
        c.preset = "summary".into();
        assert_eq!(c.active_deadline_ms(), c.rewrite_deadline_ms());
        c.presets[0].kind = Kind::Grammar;
        assert_eq!(c.active_deadline_ms(), c.deadline_ms());
        c.presets[0].kind = Kind::Rewrite;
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

    /// Without a setting, an installed runtime or `dev-paths` (tests see the
    /// installer build) nothing is relative: no `llama-server.exe` that the
    /// current folder could answer, and `check_paths` says nothing is there.
    #[test]
    fn nothing_set_means_empty_paths_not_a_relative_exe() {
        if std::env::var_os("TFL_REFINE_DIR").is_some()
            || std::env::var_os("TFL_REFINE_MODEL").is_some()
        {
            return;
        }
        let p = resolve_paths(&Config::default());
        assert_eq!(p.exe, PathBuf::new(), "no relative llama-server.exe");
        assert_eq!(p.model, PathBuf::new());
        assert_eq!(
            check_paths(&p).unwrap_err(),
            "Refinement is not set up yet (runtime missing). It downloads on the Setup page."
        );
    }

    #[test]
    fn missing_runtime_and_model_give_clear_messages() {
        let c = Config {
            server_dir: Some(r"Z:\nope".into()),
            ..Config::default()
        };
        if std::env::var_os("TFL_REFINE_DIR").is_none() {
            let e = check_paths(&resolve_paths(&c)).unwrap_err();
            assert!(
                e.starts_with("Refinement is not set up yet (runtime missing at Z:"),
                "{e}"
            );
        }
        let exe = std::env::current_exe().unwrap();
        let p = Paths {
            exe: exe.clone(),
            model: PathBuf::from(r"Z:\nope\m.gguf"),
        };
        assert!(check_paths(&p)
            .unwrap_err()
            .starts_with("Refinement is not set up yet (model missing"));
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
