//! Stub registered in wave 3; the live_transcript agent owns this folder and `src/modules/live_transcript/`.

use super::Module;

pub struct LiveTranscript;

impl Module for LiveTranscript {
    fn name(&self) -> &'static str {
        "live_transcript"
    }

    fn default_enabled(&self) -> bool {
        false
    }
}
