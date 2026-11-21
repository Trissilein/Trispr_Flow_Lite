//! One paste path: snapshot the clipboard, put the text, Ctrl+V, restore.
//!
//! Rules (Codex review W1):
//! - Restore waits 350 ms because the target app reads the clipboard
//!   asynchronously (old app, `lib.rs`).
//! - The user's original survives back-to-back dictations: while a restore
//!   is pending, the next paste reuses that original instead of
//!   snapshotting our own text.
//! - A failed or incomplete snapshot is never restored (a restore empties the
//!   clipboard first). The dictated text then stays on the clipboard.

use crate::core::platform::{self, ClipboardSnapshot};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const RESTORE_DELAY: Duration = Duration::from_millis(350);
const MODIFIER_WAIT: Duration = Duration::from_millis(1000);

/// The OS side of pasting; faked in tests.
pub trait Clip: Send + Sync + 'static {
    fn wait_modifiers_released(&self) -> bool;
    /// The window the text goes to (foreground just before Ctrl+V).
    fn target(&self) -> Option<isize> {
        None
    }
    fn snapshot(&self) -> Result<ClipboardSnapshot, String>;
    fn set_text(&self, text: &str) -> Result<(), String>;
    fn send_paste(&self) -> Result<(), String>;
    fn restore(&self, snapshot: ClipboardSnapshot) -> Result<(), String>;
}

struct System;

impl Clip for System {
    fn wait_modifiers_released(&self) -> bool {
        platform::wait_modifiers_released(MODIFIER_WAIT)
    }
    fn target(&self) -> Option<isize> {
        platform::foreground_window()
    }
    fn snapshot(&self) -> Result<ClipboardSnapshot, String> {
        platform::clipboard_snapshot()
    }
    fn set_text(&self, text: &str) -> Result<(), String> {
        platform::clipboard_set_text(text)
    }
    fn send_paste(&self) -> Result<(), String> {
        platform::send_ctrl_v()
    }
    fn restore(&self, snapshot: ClipboardSnapshot) -> Result<(), String> {
        platform::clipboard_restore(snapshot)
    }
}

pub struct Paster<C: Clip> {
    clip: C,
    delay: Duration,
    /// The user's original clipboard while a restore is pending.
    pending: Mutex<Option<(u64, ClipboardSnapshot)>>,
    generation: AtomicU64,
}

impl<C: Clip> Paster<C> {
    pub fn new(clip: C, delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            clip,
            delay,
            pending: Mutex::new(None),
            generation: AtomicU64::new(0),
        })
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Option<(u64, ClipboardSnapshot)>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns the window the text went to, if known.
    pub fn paste(self: &Arc<Self>, text: &str) -> Result<Option<isize>, String> {
        if !self.clip.wait_modifiers_released() {
            log::warn!("paste: modifier keys still held after 1 s, pasting anyway");
        }
        // Held across set and send so a pending restore cannot run in between.
        let mut pending = self.pending();
        let original = match pending.take() {
            Some((_, snapshot)) => Some(snapshot),
            None => match self.clip.snapshot() {
                Ok(s) if s.complete => Some(s),
                Ok(_) => {
                    log::warn!("paste: clipboard holds formats that cannot be copied; it will keep the dictated text");
                    None
                }
                Err(e) => {
                    log::warn!(
                        "paste: no clipboard snapshot ({e}); it will keep the dictated text"
                    );
                    None
                }
            },
        };
        let target = self.clip.target();
        let sent = self
            .clip
            .set_text(text)
            .and_then(|()| self.clip.send_paste());
        if let Err(e) = sent {
            if let Some(o) = original {
                if let Err(r) = self.clip.restore(o) {
                    log::warn!("paste: clipboard restore failed: {r}");
                }
            }
            return Err(e);
        }
        let Some(original) = original else {
            return Ok(target);
        };
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        *pending = Some((generation, original));
        drop(pending);
        let me = self.clone();
        let restore = move || {
            std::thread::sleep(me.delay);
            let mut pending = me.pending();
            if pending.as_ref().is_some_and(|(g, _)| *g == generation) {
                let (_, snapshot) = pending.take().expect("checked");
                if let Err(e) = me.clip.restore(snapshot) {
                    log::warn!("paste: clipboard restore failed: {e}");
                }
            }
        };
        if let Err(e) = std::thread::Builder::new()
            .name("clipboard-restore".into())
            .spawn(restore)
        {
            log::warn!("paste: cannot spawn restore thread ({e}); the next paste restores");
        }
        Ok(target)
    }
}

/// The one paste path. `Ok(target)` names the window the text went to.
pub fn paste(text: &str) -> Result<Option<isize>, String> {
    static PASTER: OnceLock<Arc<Paster<System>>> = OnceLock::new();
    PASTER
        .get_or_init(|| Paster::new(System, RESTORE_DELAY))
        .paste(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clipboard holding one text; snapshot and restore copy it.
    #[derive(Default)]
    struct Fake {
        text: Mutex<String>,
        snapshot_fails: bool,
        incomplete: bool,
        paste_fails: bool,
        restores: Mutex<usize>,
    }

    impl Clip for Fake {
        fn wait_modifiers_released(&self) -> bool {
            true
        }
        fn snapshot(&self) -> Result<ClipboardSnapshot, String> {
            if self.snapshot_fails {
                return Err("busy".into());
            }
            Ok(ClipboardSnapshot {
                formats: vec![(13, self.text.lock().unwrap().clone().into_bytes())],
                complete: !self.incomplete,
            })
        }
        fn set_text(&self, text: &str) -> Result<(), String> {
            *self.text.lock().unwrap() = text.into();
            Ok(())
        }
        fn send_paste(&self) -> Result<(), String> {
            if self.paste_fails {
                Err("blocked".into())
            } else {
                Ok(())
            }
        }
        fn restore(&self, s: ClipboardSnapshot) -> Result<(), String> {
            *self.restores.lock().unwrap() += 1;
            *self.text.lock().unwrap() = String::from_utf8(s.formats[0].1.clone()).unwrap();
            Ok(())
        }
    }

    fn fake(f: Fake) -> Arc<Paster<Fake>> {
        *f.text.lock().unwrap() = "user".into();
        Paster::new(f, Duration::from_millis(60))
    }

    fn text(p: &Paster<Fake>) -> String {
        p.clip.text.lock().unwrap().clone()
    }

    #[test]
    fn original_returns_after_one_paste() {
        let p = fake(Fake::default());
        p.paste("one").unwrap();
        assert_eq!(text(&p), "one");
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(text(&p), "user");
    }

    #[test]
    fn original_survives_two_quick_pastes() {
        let p = fake(Fake::default());
        p.paste("one").unwrap();
        p.paste("two").unwrap();
        assert_eq!(text(&p), "two");
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(text(&p), "user");
        assert_eq!(*p.clip.restores.lock().unwrap(), 1);
    }

    #[test]
    fn failed_snapshot_is_never_restored() {
        let p = fake(Fake {
            snapshot_fails: true,
            ..Fake::default()
        });
        p.paste("one").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(text(&p), "one");
        assert_eq!(*p.clip.restores.lock().unwrap(), 0);
    }

    #[test]
    fn incomplete_snapshot_is_never_restored() {
        let p = fake(Fake {
            incomplete: true,
            ..Fake::default()
        });
        p.paste("one").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(*p.clip.restores.lock().unwrap(), 0);
    }

    #[test]
    fn failed_keystroke_restores_at_once() {
        let p = fake(Fake {
            paste_fails: true,
            ..Fake::default()
        });
        assert!(p.paste("one").is_err());
        assert_eq!(text(&p), "user");
    }

    /// Needs a desktop session with a clipboard: `cargo test -- --ignored clipboard`.
    #[test]
    #[ignore]
    fn clipboard_round_trip() {
        let original = platform::clipboard_snapshot().unwrap();
        platform::clipboard_set_text("before äöü").unwrap();
        let snap = platform::clipboard_snapshot().unwrap();
        assert!(snap.complete);
        platform::clipboard_set_text("dictated").unwrap();
        assert_eq!(platform::clipboard_get_text().as_deref(), Some("dictated"));
        platform::clipboard_restore(snap).unwrap();
        assert_eq!(
            platform::clipboard_get_text().as_deref(),
            Some("before äöü")
        );
        if original.complete {
            platform::clipboard_restore(original).unwrap();
        }
    }
}
