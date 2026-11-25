//! The app's own update: the signed installer of the GitHub releases (`tauri-plugin-updater`; endpoint and
//! public key in `tauri.conf.json`). Looked up and installed only on a click. The plugin's own commands are
//! granted to no window (capabilities): only this module reaches them.

use super::{dev_env, may_swap, rt, set_live, ModuleContext};
use crate::core::Lock;
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri_plugin_updater::{Update, UpdaterExt};

/// What the last click found: `state` `ok`, `newer` (with its `version`), `unknown` (no release published yet) or
/// `error`, when (`at`, ms) and the update to install, kept in memory (the UI never sends a URL).
#[derive(Clone, Serialize)]
pub struct AppUpdate {
    pub state: &'static str,
    pub text: String,
    pub version: Option<String>,
    pub at: u64,
    #[serde(skip)]
    update: Option<Update>,
}

fn is_unpublished(e: &str) -> bool {
    let e = e.to_lowercase();
    ["valid release json", "404"].iter().any(|k| e.contains(k))
}

pub(super) fn verdict(r: Result<Option<Update>, String>) -> AppUpdate {
    let (state, text, update) = match r {
        Ok(Some(u)) => ("newer", format!("App {} available", u.version), Some(u)),
        Ok(None) => (
            "ok",
            format!("App {} is current", env!("CARGO_PKG_VERSION")),
            None,
        ),
        // No published release (404, private repo, no latest.json) is not a failure.
        Err(e) if is_unpublished(&e) => ("unknown", "No app release published yet".into(), None),
        Err(e) => ("error", format!("Could not check: {e}"), None),
    };
    AppUpdate {
        state,
        text,
        version: update.as_ref().map(|u| u.version.clone()),
        at: super::now_ms(),
        update,
    }
}

/// One request to the release endpoint (`TFL_UPDATER_ENDPOINT` in a `dev-paths` build replaces it).
pub fn look(ctx: &ModuleContext) -> AppUpdate {
    #[cfg(test)]
    tests::LOOKS.fetch_add(1, Ordering::Relaxed);
    let Some(app) = &ctx.app else {
        return verdict(Err("no window system".into()));
    };
    let r: Result<_, Box<dyn std::error::Error>> = tauri::async_runtime::block_on(async {
        let mut b = app.updater_builder().timeout(Duration::from_secs(10));
        if let Some(e) = dev_env("TFL_UPDATER_ENDPOINT") {
            b = b.endpoints(vec![e.parse()?])?;
        }
        Ok(b.build()?.check().await?)
    });
    verdict(r.map_err(|e| e.to_string()))
}

/// "Install and restart": download (the plugin verifies the signature), then the installer ends this process.
/// Refused in a development build and during a dictation.
pub fn install(ctx: &ModuleContext) -> Result<(), String> {
    let u = rt().app.locked().clone().and_then(|a| a.update);
    let u = u.ok_or("No app update is known; click Check now first.")?;
    if cfg!(feature = "dev-paths") {
        return Err("A development build is not updated from releases.".into());
    }
    // The engine's own files are the strictest case: an idle engine is stopped, a dictation refuses.
    may_swap(ctx, "engine_dir")?;
    let title = format!("Trispr Flow Lite {}", u.version);
    set_live(ctx, true, |l| {
        (l.phase, l.title, l.done, l.total) = ("downloading", title, 0, 0)
    });
    let more = |n: usize, total: Option<u64>| {
        set_live(ctx, false, |l| {
            (l.done, l.total) = (l.done + n as u64, total.unwrap_or(0))
        })
    };
    let bytes = tauri::async_runtime::block_on(u.download(more, || ()))
        .map_err(|e| format!("Download failed: {e}"))?;
    if rt().cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    u.install(bytes).map_err(|e| format!("Install failed: {e}"))
}

#[cfg(test)]
pub(crate) mod tests {
    pub static LOOKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
}
