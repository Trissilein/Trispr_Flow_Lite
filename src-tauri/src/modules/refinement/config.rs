//! Settings of the refinement module (`modules.refinement`), the two prompt
//! presets and where the runtime and the model are found.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Measured in M10 (docs/TECH-CHECK.md): the only prompt that never translated.
pub const PROMPT_MINIMAL: &str = "You clean up dictated text. Remove filler words (for example \"ähm\", \"äh\", \"uh\", \"um\") and spoken self-corrections: when the speaker corrects themselves, keep only the corrected version. Keep the language of every sentence exactly as spoken: German stays German, English stays English, mixed stays mixed. Never translate. Never add, answer, explain or reorder anything. Keep all other words unchanged. Output only the cleaned text.";

/// Also adds punctuation and paragraphs; closest to a clean result on Qwen, but it may translate a phrase.
pub const PROMPT_COPY_WORDS: &str = "You are a copy editor for dictated text, not a translator and not a rewriter. Copy the input word for word, in the same language, in the same order. Only do these three things: (1) delete filler words such as \"ähm\", \"äh\", \"uh\", \"um\" and empty interjections like \"also,\" or \"genau,\" used as filler; (2) when the speaker corrects themselves (\"no wait\", \"nein\", \"ich meine\"), delete the corrected-away words and keep the correction; (3) add punctuation and capitalisation, and a blank line where the topic changes. Every other word must stay exactly as written. German sentences stay German, English sentences stay English, even when they alternate. Output only the resulting text.";

/// Dev defaults of the build PC, only with the `dev-paths` feature (see
/// Cargo.toml); without it the updater's installed paths or the user's own.
#[cfg(feature = "dev-paths")]
const DEV_SERVER_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../spikes/llama/server");
#[cfg(feature = "dev-paths")]
const DEV_MODEL: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../spikes/llama/models/Qwen3.5-4B-Q4_K_M.gguf"
);
#[cfg(not(feature = "dev-paths"))]
const DEV_SERVER_DIR: &str = "";
#[cfg(not(feature = "dev-paths"))]
const DEV_MODEL: &str = "";

pub const MIN_DEADLINE_MS: u64 = 500;
pub const MAX_DEADLINE_MS: u64 = 15_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// b-minimal: fillers and self-corrections out, nothing else.
    #[default]
    Minimal,
    /// e-copy-words: same plus punctuation and paragraphs.
    CopyWords,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Folder that holds `llama-server.exe`. None = development default.
    pub server_dir: Option<String>,
    /// GGUF model file. None = development default.
    pub model_path: Option<String>,
    pub preset: Preset,
    /// Replaces the preset when it has text.
    pub custom_prompt: String,
    /// Time the text stage may take before the raw text is pasted.
    ///
    /// 2.5 s: a warm Qwen3.5-4B answers a 50 word dictation in well under a
    /// second (see docs/TECH-CHECK.md T4), so 2.5 s leaves room for a long
    /// take and a busy GPU, while a miss still costs less than a breath.
    pub deadline_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server_dir: None,
            model_path: None,
            preset: Preset::Minimal,
            custom_prompt: String::new(),
            deadline_ms: 2500,
        }
    }
}

impl Config {
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms.clamp(MIN_DEADLINE_MS, MAX_DEADLINE_MS)
    }

    pub fn system_prompt(&self) -> &str {
        let custom = self.custom_prompt.trim();
        if !custom.is_empty() {
            return custom;
        }
        match self.preset {
            Preset::Minimal => PROMPT_MINIMAL,
            Preset::CopyWords => PROMPT_COPY_WORDS,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    pub exe: PathBuf,
    pub model: PathBuf,
}

/// Env (`TFL_REFINE_DIR`, `TFL_REFINE_MODEL`) beats settings beats the dev default.
pub fn resolve_paths(c: &Config) -> Paths {
    let pick = |env: &str, setting: &Option<String>, dev: &str| -> PathBuf {
        std::env::var(env)
            .ok()
            .filter(|v| !v.trim().is_empty())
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
            "Refinement runtime not found at {}. Set server_dir in the refinement settings or TFL_REFINE_DIR.",
            p.exe.display()
        ));
    }
    if !p.model.is_file() {
        return Err(format!(
            "Refinement model not found at {}. Set model_path in the refinement settings or TFL_REFINE_MODEL.",
            p.model.display()
        ));
    }
    Ok(())
}

/// Answer budget for one text: the cleaned text is never longer than the
/// input, so about one token per 3 characters plus headroom is enough.
pub fn max_tokens(text: &str) -> u32 {
    ((text.chars().count() / 2) as u32 + 64).min(1536)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::Settings;
    use serde_json::json;

    #[test]
    fn presets_match_the_measured_prompt_files() {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tools/measure/dictations/prompts/"
        );
        for (name, text) in [
            ("b-minimal.txt", PROMPT_MINIMAL),
            ("e-copy-words.txt", PROMPT_COPY_WORDS),
        ] {
            let file = std::fs::read_to_string(format!("{dir}{name}")).unwrap();
            assert_eq!(file.trim(), text, "{name} drifted from the constant");
        }
    }

    #[test]
    fn prompt_choice() {
        let mut c = Config::default();
        assert_eq!(c.system_prompt(), PROMPT_MINIMAL);
        c.preset = Preset::CopyWords;
        assert_eq!(c.system_prompt(), PROMPT_COPY_WORDS);
        c.custom_prompt = "  Make it formal.  ".into();
        assert_eq!(c.system_prompt(), "Make it formal.");
        c.custom_prompt = "   ".into();
        assert_eq!(c.system_prompt(), PROMPT_COPY_WORDS);
    }

    #[test]
    fn deadline_is_clamped() {
        let mut c = Config::default();
        assert_eq!(c.deadline_ms(), 2500);
        c.deadline_ms = 5;
        assert_eq!(c.deadline_ms(), MIN_DEADLINE_MS);
        c.deadline_ms = 10_000_000;
        assert_eq!(c.deadline_ms(), MAX_DEADLINE_MS);
    }

    #[test]
    fn settings_round_trip_and_tolerance() {
        let mut s = Settings::default();
        s.modules.insert(
            "refinement".into(),
            json!({"enabled": true, "preset": "copy_words", "deadline_ms": "oops", "custom_prompt": "x"}),
        );
        let c: Config = s.module_config("refinement");
        assert_eq!(c.preset, Preset::CopyWords);
        assert_eq!(c.deadline_ms, 2500, "wrong type keeps the default");
        assert_eq!(c.custom_prompt, "x");
        let none: Config = Settings::default().module_config("refinement");
        assert_eq!(none, Config::default());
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
        assert_eq!(max_tokens(""), 64);
        assert_eq!(max_tokens(&"a".repeat(400)), 264);
        assert_eq!(max_tokens(&"a".repeat(100_000)), 1536);
    }
}
