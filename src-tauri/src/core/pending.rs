//! Stage 2 of "paste when no text field has focus": a dictation that found none waits for the next text
//! field that gets focus, `paste_wait_s` at most, and is pasted there once. `Pending` is the pure rule; `PendingPaste`
//! runs it: the focus watcher (`core::focus::watch`) exists only while a dictation waits, so nothing runs at
//! idle. Never into a password field, never into this app's own windows (`classify` calls those unknown),
//! Esc and the timeout end the wait, a new dictation replaces it.

use crate::core::events::{Event, EventBus};
use crate::core::focus::{self, Field, Watch};
use crate::core::pipeline::paste_here;
use crate::core::{spawn_or_log, unix_ms, Lock};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the caller has to announce or do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Armed {
        until_ms: u64,
    },
    /// `timeout`, `cancelled` or `replaced`.
    Ended(&'static str),
    /// Paste this text now; the wait is over.
    Paste(String),
}

#[derive(Debug, Default)]
pub struct Pending {
    /// The text and when its wait ends (unix ms).
    slot: Option<(String, u64)>,
}

impl Pending {
    pub fn active(&self) -> bool {
        self.slot.is_some()
    }

    /// A new dictation replaces the one that waits.
    pub fn arm(&mut self, text: String, now_ms: u64, wait: Duration) -> Vec<Effect> {
        let mut out = Vec::new();
        if self.slot.take().is_some() {
            out.push(Effect::Ended("replaced"));
        }
        if !text.trim().is_empty() {
            let until_ms = now_ms + wait.as_millis() as u64;
            self.slot = Some((text, until_ms));
            out.push(Effect::Armed { until_ms });
        }
        out
    }

    /// The focus moved to `field`. Only a text field takes the text, and only once.
    pub fn on_focus(&mut self, field: Field, now_ms: u64) -> Option<Effect> {
        if let Some(ended) = self.tick(now_ms) {
            return Some(ended);
        }
        let (text, _) = self.slot.take_if(|_| field == Field::Text)?;
        Some(Effect::Paste(text))
    }

    pub fn cancel(&mut self, reason: &'static str) -> Option<Effect> {
        self.slot.take().map(|_| Effect::Ended(reason))
    }

    /// The deadline passed.
    pub fn tick(&mut self, now_ms: u64) -> Option<Effect> {
        let late = self
            .slot
            .as_ref()
            .is_some_and(|(_, until)| *until <= now_ms);
        late.then(|| self.cancel("timeout")).flatten()
    }
}

struct Inner {
    rule: Pending,
    /// Alive exactly while a dictation waits.
    watch: Option<Watch>,
}

/// The waiting dictation of the app.
pub struct PendingPaste {
    bus: Arc<EventBus>,
    inner: Mutex<Inner>,
}

impl PendingPaste {
    pub fn new(bus: Arc<EventBus>) -> Arc<Self> {
        Arc::new(Self {
            bus,
            inner: Mutex::new(Inner {
                rule: Pending::default(),
                watch: None,
            }),
        })
    }

    pub fn active(&self) -> bool {
        self.inner.locked().rule.active()
    }

    /// Wait with `text` for the next text field.
    pub fn arm(self: &Arc<Self>, text: String, wait: Duration) {
        let mut inner = self.inner.locked();
        let mut effects = inner.rule.arm(text, unix_ms(), wait);
        inner.watch = None;
        if inner.rule.active() {
            let (on_field, on_timeout) = (Arc::downgrade(self), Arc::downgrade(self));
            inner.watch = focus::watch(
                wait,
                move |field| on_field.upgrade().is_some_and(|me| me.focused(field)),
                move || {
                    if let Some(me) = on_timeout.upgrade() {
                        me.cancel("timeout");
                    }
                },
            );
            if inner.watch.is_none() {
                log::warn!("pending paste: no focus watcher, the text is not held");
                inner.rule.cancel("cancelled");
                effects.retain(|e| !matches!(e, Effect::Armed { .. }));
            }
        }
        drop(inner);
        effects.into_iter().for_each(|e| self.announce(e));
    }

    pub fn cancel(&self, reason: &'static str) {
        let ended = {
            let mut inner = self.inner.locked();
            inner.watch = None;
            inner.rule.cancel(reason)
        };
        ended.into_iter().for_each(|e| self.announce(e));
    }

    /// On the watcher thread: `true` ends the watcher.
    fn focused(self: &Arc<Self>, field: Field) -> bool {
        let effect = self.inner.locked().rule.on_focus(field, unix_ms());
        match effect {
            Some(Effect::Paste(text)) => {
                self.inner.locked().watch = None;
                let me = self.clone();
                // Off the watcher: the paste waits for the modifier keys.
                spawn_or_log("pending-paste", move || {
                    let window = focus::foreground_title();
                    paste_here(&me.bus, &text);
                    me.bus.publish(Event::PendingEnded {
                        reason: "pasted".into(),
                        window,
                    });
                });
                true
            }
            Some(ended) => {
                self.inner.locked().watch = None;
                self.announce(ended);
                true
            }
            None => false,
        }
    }

    fn announce(&self, effect: Effect) {
        match effect {
            Effect::Armed { until_ms } => self.bus.publish(Event::PendingPaste { until_ms }),
            Effect::Ended(reason) => self.bus.publish(Event::PendingEnded {
                reason: reason.into(),
                window: None,
            }),
            Effect::Paste(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_000_000;
    const WAIT: Duration = Duration::from_secs(20);

    fn armed() -> Pending {
        let mut p = Pending::default();
        assert_eq!(
            p.arm("hello".into(), T0, WAIT),
            vec![Effect::Armed {
                until_ms: T0 + 20_000
            }]
        );
        p
    }

    #[test]
    fn a_text_field_gets_the_text_once() {
        let mut p = armed();
        assert_eq!(
            p.on_focus(Field::Text, T0 + 3_000),
            Some(Effect::Paste("hello".into()))
        );
        assert!(!p.active());
        assert_eq!(p.on_focus(Field::Text, T0 + 4_000), None, "only once");
    }

    #[test]
    fn everything_but_a_text_field_is_ignored_and_the_wait_goes_on() {
        let mut p = armed();
        // NotText, Unknown (also what the focus code says about this app's own windows) and Password.
        for field in [Field::NotText, Field::Unknown, Field::Password] {
            assert_eq!(p.on_focus(field, T0 + 1_000), None, "{field:?}");
            assert!(p.active(), "{field:?}");
        }
        assert_eq!(
            p.on_focus(Field::Text, T0 + 2_000),
            Some(Effect::Paste("hello".into()))
        );
    }

    #[test]
    fn the_deadline_ends_the_wait_even_when_a_text_field_comes_late() {
        let mut p = armed();
        assert_eq!(p.tick(T0 + 19_999), None);
        assert_eq!(p.tick(T0 + 20_000), Some(Effect::Ended("timeout")));
        assert!(!p.active());
        let mut p = armed();
        assert_eq!(
            p.on_focus(Field::Text, T0 + 20_001),
            Some(Effect::Ended("timeout")),
            "too late: not pasted"
        );
    }

    #[test]
    fn esc_cancels() {
        let mut p = armed();
        assert_eq!(p.cancel("cancelled"), Some(Effect::Ended("cancelled")));
        assert_eq!(p.cancel("cancelled"), None);
        assert_eq!(p.on_focus(Field::Text, T0 + 1), None);
    }

    #[test]
    fn a_new_dictation_replaces_the_waiting_one() {
        let mut p = armed();
        let out = p.arm("second".into(), T0 + 5_000, WAIT);
        assert_eq!(
            out,
            vec![
                Effect::Ended("replaced"),
                Effect::Armed {
                    until_ms: T0 + 25_000
                }
            ]
        );
        assert_eq!(
            p.on_focus(Field::Text, T0 + 6_000),
            Some(Effect::Paste("second".into()))
        );
    }

    #[test]
    fn an_empty_text_does_not_wait() {
        let mut p = Pending::default();
        assert!(p.arm("  ".into(), T0, WAIT).is_empty());
        assert!(!p.active());
    }

    #[test]
    fn the_wait_is_the_one_given() {
        let mut p = Pending::default();
        let ten = Duration::from_secs(10);
        assert_eq!(
            p.arm("hi".into(), T0, ten),
            vec![Effect::Armed {
                until_ms: T0 + 10_000
            }]
        );
        assert_eq!(p.tick(T0 + 9_999), None);
        assert_eq!(p.tick(T0 + 10_000), Some(Effect::Ended("timeout")));
    }
}
