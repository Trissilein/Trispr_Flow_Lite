//! Refinement: optional text stage through a `llama-server` child process.
//! Stub registered in wave 1; wave 2 (refinement agent) owns this folder and
//! `src/modules/refinement/` in the frontend.
//!
//! Plan (BUILD-BRIEF): `text_stage()` returns the deadline, `transform_text`
//! calls llama-server (own port, started with `core::platform::hide_console`
//! and `assign_to_job`), settings in `modules.refinement`. The registry pastes
//! the unrefined text when the deadline is missed.

use super::Module;

pub struct Refinement;

impl Module for Refinement {
    fn name(&self) -> &'static str {
        "refinement"
    }

    fn default_enabled(&self) -> bool {
        false
    }
}
