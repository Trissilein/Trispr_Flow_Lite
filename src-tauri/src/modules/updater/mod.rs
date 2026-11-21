//! Stub registered in wave 3; the updater agent owns this folder and `src/modules/updater/`.

use super::Module;

pub struct Updater;

impl Module for Updater {
    fn name(&self) -> &'static str {
        "updater"
    }

    fn default_enabled(&self) -> bool {
        false
    }
}
