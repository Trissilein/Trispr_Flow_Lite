//! What dictation cannot work without. Core never names a module
//! (see `crate::modules` and docs/ARCHITECTURE.md).

pub mod audio;
pub mod child;
pub mod cleanup;
pub mod detect;
pub mod dictation;
pub mod engine;
pub mod errors;
pub mod events;
pub mod focus;
pub mod guard;
pub mod hotkey;
pub mod logging;
pub mod paste;
pub mod paths;
pub mod pending;
pub mod pipeline;
pub mod platform;
pub mod settings;
pub mod window;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

/// `lock()` that keeps working after a thread panicked while holding the
/// lock: the data is still usable, and a dictation app must not stop.
pub trait Lock<T> {
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T> Lock<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Unix time in milliseconds (0 before 1970).
pub fn unix_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as u64)
}

/// Edit distance between two texts (insert, delete, replace: one each).
pub fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (prev + usize::from(x != y))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// A named thread. `Err` when the OS refuses one; callers decide whether
/// that matters (the pipeline turns it into an input).
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map(|_| ())
}

/// `spawn` for a thread whose absence the caller survives: a refusal is
/// only logged.
pub fn spawn_or_log(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = spawn(name, f) {
        log::error!("{name}: cannot start the thread ({e})");
    }
}

/// Core services that modules may use (see `ModuleContext`).
#[derive(Clone)]
pub struct CoreHandles {
    pub pipeline: Arc<pipeline::Pipeline>,
    pub engine: Arc<engine::Engine>,
    pub capture: Arc<audio::Capture>,
}

/// A build for developers (debug or `dev-paths`), never one for others.
const fn dev_build() -> bool {
    cfg!(any(debug_assertions, feature = "dev-paths"))
}

/// A developer override from the environment (`TFL_ENGINE_DIR`, `TFL_DATA_DIR`,
/// ...): only in debug builds and builds with `dev-paths`. A build for others
/// ignores them, or whoever can set the environment could start a program of
/// their own.
pub fn dev_env(name: &str) -> Option<String> {
    if !dev_build() {
        return None;
    }
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// The installed app's folder under `%LOCALAPPDATA%`, and the one of developer builds: they never share data, so an
/// uninstall can never reach the latter (2026-11-27).
pub const DIR: &str = "TrisprFlowLite";
pub const DEV_DIR: &str = "TrisprFlowLite-dev";

/// `%LOCALAPPDATA%\TrisprFlowLite` (developer builds: `TrisprFlowLite-dev`), or `TFL_DATA_DIR` when set (`dev_env`).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = dev_env("TFL_DATA_DIR") {
        return PathBuf::from(dir);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(if dev_build() { DEV_DIR } else { DIR })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Debug builds and `dev-paths` read the environment; a release build
    /// without the feature (`cargo test --release --no-default-features`)
    /// must not, whatever the variable holds.
    #[test]
    fn env_overrides_exist_only_in_dev_builds() {
        std::env::set_var("TFL_DEV_ENV_PROBE", "x");
        std::env::set_var("TFL_DEV_ENV_BLANK", "  ");
        let dev = cfg!(any(debug_assertions, feature = "dev-paths"));
        assert_eq!(dev_env("TFL_DEV_ENV_PROBE").is_some(), dev);
        assert_eq!(dev_env("TFL_DEV_ENV_BLANK"), None, "blank counts as unset");
        assert_eq!(dev_env("TFL_DEV_ENV_UNSET"), None);
    }

    /// Developer builds (these tests are one) never use the installed app's folder.
    #[test]
    fn dev_builds_have_their_own_data_folder() {
        if std::env::var_os("TFL_DATA_DIR").is_none() {
            assert_eq!(data_dir().file_name().unwrap(), DEV_DIR);
        }
    }
}
