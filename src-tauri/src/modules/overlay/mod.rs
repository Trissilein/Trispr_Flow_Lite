//! Overlay: a small always-on-top indicator (idle, recording, transcribing,
//! refining, error). Stub registered in wave 1; wave 2 (overlay agent) owns
//! this folder and `src/modules/overlay/` in the frontend.
//!
//! Plan (BUILD-BRIEF): one webview with label "overlay" and URL
//! `modules/overlay/index.html`, created in `init`, `focusable(false)`, kept
//! alive and shown/hidden on `StateChanged`; position in
//! `modules.overlay` settings; destroyed in `shutdown`.

use super::Module;

pub struct Overlay;

impl Module for Overlay {
    fn name(&self) -> &'static str {
        "overlay"
    }

    fn default_enabled(&self) -> bool {
        true
    }
}
