//! Typed event bus: core publishes, modules and the frontend (one channel,
//! `FRONTEND_EVENT`) listen. Fields: docs/ARCHITECTURE.md, "Events".

use crate::core::dictation::Dictation;
use crate::core::pipeline::{PipelineState, TextStages};
use crate::core::{CoreHandles, Lock};
use serde::Serialize;
use std::sync::{Arc, Mutex, OnceLock};

pub const FRONTEND_EVENT: &str = "tfl:event";

/// Can the speech engine serve a take? `Ready`: its files are found and the server started once. `Missing`: engine
/// or model not installed or not found (a take is refused). `Failed`: the files are there, the server does not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineStatus {
    Ready,
    Missing,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    StateChanged {
        state: PipelineState,
    },
    /// Microphone level 0..1, about 40 per second while recording (20 for the microphone test).
    Level {
        rms: f32,
    },
    /// Final text of one dictation, before the paste.
    TextReady {
        text: String,
        duration_ms: u64,
    },
    /// Preview text while recording (live transcript module).
    Partial {
        text: String,
    },
    Pasted {
        /// Window the text went to (HWND as a number), if known.
        target: Option<isize>,
    },
    /// No text field had the focus: nothing was pasted, the text waits (the paste hotkey, History).
    /// `hotkey` is the one that pastes it.
    PasteHeld {
        hotkey: String,
    },
    /// A dictation waits for a text field to get focus (until this unix time in ms).
    PendingPaste {
        until_ms: u64,
    },
    /// The wait ended: `pasted`, `timeout`, `cancelled` (Esc) or `replaced` (a new dictation).
    /// `window` is the title of the window a `pasted` text went to.
    PendingEnded {
        reason: String,
        window: Option<String>,
    },
    Dropped {
        reason: String,
    },
    Error {
        stage: String,
        message: String,
    },
    SettingsChanged,
    /// A module's tray items changed.
    TrayChanged,
    Engine {
        running: bool,
    },
    /// The engine's readiness changed (checked at app start and after a settings change, and by every start).
    /// `message`: the sentence for `Missing` and `Failed`.
    EngineStatus {
        status: EngineStatus,
        message: Option<String>,
    },
    /// The protocol of every take, before `state_changed(idle)`.
    DictationDone(Box<Dictation>),
}

type Listener = Arc<dyn Fn(&Event) + Send + Sync>;

#[derive(Default)]
pub struct EventBus {
    listeners: Mutex<Vec<Listener>>,
    /// Core services and the registry, for `ModuleContext`; unset in tests.
    handles: OnceLock<CoreHandles>,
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
        self.listeners.locked().push(Arc::new(f));
    }

    /// Every listener on the caller's thread; they must be quick and may
    /// publish again (the list is copied first).
    pub fn publish(&self, event: Event) {
        let listeners = self.listeners.locked().clone();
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
    fn engine_status_serializes_for_the_frontend() {
        let v = serde_json::to_value(Event::EngineStatus {
            status: EngineStatus::Missing,
            message: Some("Speech engine not installed.".into()),
        })
        .unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type": "engine_status", "status": "missing", "message": "Speech engine not installed."})
        );
        let v = serde_json::to_value(Event::EngineStatus {
            status: EngineStatus::Ready,
            message: None,
        })
        .unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type": "engine_status", "status": "ready", "message": null})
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
