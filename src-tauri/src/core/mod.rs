//! What dictation cannot work without. Core never names a module
//! (see `crate::modules` and docs/ARCHITECTURE.md).

pub mod audio;
pub mod child;
pub mod cleanup;
pub mod dictation;
pub mod engine;
pub mod errors;
pub mod events;
pub mod hotkey;
pub mod logging;
pub mod paste;
pub mod paths;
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

/// A named thread. `Err` when the OS refuses one; callers decide whether
/// that matters (the pipeline turns it into an input).
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map(|_| ())
}

/// Core services that modules may use (see `ModuleContext`).
#[derive(Clone)]
pub struct CoreHandles {
    pub pipeline: Arc<pipeline::Pipeline>,
    pub engine: Arc<engine::Engine>,
    pub capture: Arc<audio::Capture>,
}

/// `%LOCALAPPDATA%\TrisprFlowLite`, or `TFL_DATA_DIR` when set (tests, measurements).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TFL_DATA_DIR") {
        return PathBuf::from(dir);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("TrisprFlowLite")
}
