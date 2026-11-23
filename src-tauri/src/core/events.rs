//! Typed event bus. Core publishes, modules and the frontend listen.
//! The frontend receives every event on one channel, `FRONTEND_EVENT`.

use crate::core::dictation::Dictation;
use crate::core::pipeline::PipelineState;
use crate::core::pipeline::TextStages;
use crate::core::CoreHandles;
use serde::Serialize;
use std::sync::{Arc, OnceLock, RwLock};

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
        /// Counts up from 1 per app run.
        id: u64,
        /// Key held (or toggle on), without pre-roll and grace.
        duration_ms: u64,
        /// Language code from settings ("de", "en"); `None` when set to auto.
        language: Option<String>,
        /// Unix time in ms when the take started.
        at_ms: u64,
    },
    /// Preview text while recording (live transcript module).
    #[allow(dead_code)] // module API, used from wave 3 on
    Partial {
        text: String,
    },
    Pasted {
        chars: usize,
        /// `id` of the `text_ready` this paste belongs to.
        id: u64,
        /// Window the text went to (HWND as a number), if known.
        target: Option<isize>,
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
    /// A module's tray items changed; the tray menu is rebuilt.
    TrayChanged,
    Engine {
        running: bool,
    },
    /// The whole protocol of one take, at its end (pasted, cancelled,
    /// dropped or failed), before `state_changed(idle)`. Fields flat next to
    /// `type`.
    DictationDone(Box<Dictation>),
}

type Listener = Arc<dyn Fn(&Event) + Send + Sync>;

#[derive(Default)]
pub struct EventBus {
    listeners: RwLock<Vec<Listener>>,
    /// The app's core services, reachable from every module through the bus
    /// (`ModuleContext::pipeline()` and friends). Unset in tests and the
    /// self-test.
    handles: OnceLock<CoreHandles>,
    /// The module hooks (registry), so a module can ask for the joined
    /// engine prompt (`ModuleContext::engine_prompt`).
    stages: OnceLock<Arc<dyn TextStages>>,
}

impl EventBus {
    pub fn attach(&self, handles: CoreHandles) {
        let _ = self.handles.set(handles);
    }

    pub fn handles(&self) -> Option<&CoreHandles> {
        self.handles.get()
    }

    pub fn set_stages(&self, stages: Arc<dyn TextStages>) {
        let _ = self.stages.set(stages);
    }

    pub fn stages(&self) -> Option<&Arc<dyn TextStages>> {
        self.stages.get()
    }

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
