//! Stub registered in wave 3; the vad agent owns this folder and `src/modules/vad/`.

use super::Module;

pub struct Vad;

impl Module for Vad {
    fn name(&self) -> &'static str {
        "vad"
    }

    fn default_enabled(&self) -> bool {
        false
    }
}
