//! Stub registered in wave 3; the vocab agent owns this folder and `src/modules/vocab/`.

use super::Module;

pub struct Vocab;

impl Module for Vocab {
    fn name(&self) -> &'static str {
        "vocab"
    }

    fn default_enabled(&self) -> bool {
        false
    }
}
