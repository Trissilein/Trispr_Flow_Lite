//! Typed event bus. Core publishes, modules and the frontend listen.
//! The frontend receives every event on one channel, `FRONTEND_EVENT`.

use crate::core::pipeline::PipelineState;
use serde::Serialize;
use std::sync::{Arc, RwLock};

pub const FRONTEND_EVENT: &str = "tfl:event";

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    StateChanged {
        state: PipelineState,
    },
    /// Microphone level 0..1, about 20 per second, only while recording.
    Level {
        rms: f32,
    },
    /// Final text of one dictation, before the paste.
    TextReady {
        raw: String,
        text: String,
    },
    Pasted {
        chars: usize,
    },
    /// The dictation ended without text (too short, silence, hallucination).
    Dropped {
        reason: String,
    },
    Error {
        stage: String,
        message: String,
    },
    SettingsChanged,
    Engine {
        running: bool,
    },
}

type Listener = Arc<dyn Fn(&Event) + Send + Sync>;

#[derive(Default)]
pub struct EventBus {
    listeners: RwLock<Vec<Listener>>,
}

impl EventBus {
    pub fn subscribe(&self, f: impl Fn(&Event) + Send + Sync + 'static) {
        self.listeners
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::new(f));
    }

    /// Calls every listener on the caller's thread. Listeners must be quick;
    /// they may publish again (the list is copied before the calls).
    pub fn publish(&self, event: Event) {
        let listeners = self
            .listeners
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for l in listeners {
            l(&event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn publish_reaches_listeners_and_allows_reentry() {
        let bus = Arc::new(EventBus::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (s, b) = (seen.clone(), bus.clone());
        bus.subscribe(move |e| {
            s.lock().unwrap().push(e.clone());
            if matches!(e, Event::SettingsChanged) {
                b.publish(Event::Engine { running: true });
            }
        });
        bus.publish(Event::SettingsChanged);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![Event::SettingsChanged, Event::Engine { running: true }]
        );
    }

    #[test]
    fn serializes_with_type_tag() {
        let v = serde_json::to_value(Event::StateChanged {
            state: PipelineState::Recording,
        })
        .unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type": "state_changed", "state": "recording"})
        );
    }
}
