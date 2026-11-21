//! Stub registered in wave 3; the history agent owns this folder and `src/modules/history/`.

use super::Module;

pub struct History;

impl Module for History {
    fn name(&self) -> &'static str {
        "history"
    }

    fn default_enabled(&self) -> bool {
        true
    }
}
