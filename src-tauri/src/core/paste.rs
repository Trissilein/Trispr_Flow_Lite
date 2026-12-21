//! One paste path: snapshot the clipboard, put the text, Ctrl+V, restore
//! after 350 ms (the target reads the clipboard asynchronously). While a
//! restore is pending, the next paste reuses that original instead of
//! snapshotting our text. A snapshot that missed formats (Explorer's
//! delay-rendered ones) is still restored with what was copied; only when
//! nothing could be copied the dictated text stays.
//!
//! The text goes on the clipboard delay-rendered: the target program has to ask for it, and that is the proof that
//! the Ctrl+V arrived (some games ignore injected keys and nothing else tells). Nobody asked within
//! `CONFIRM_WAIT`: `UNCONFIRMED_NOTE`, as an error. Delayed rendering that cannot be set up is today's immediate
//! set, and counts as pasted.
//!
//! Before a paste the focus is asked (`core::focus`): on something that cannot take text (a button, the
//! desktop) nothing is touched and the paste is `Delivery::Held`. Unknown is no reason to hold.

use crate::core::focus::{self, Field};
use crate::core::platform::{self, ClipboardSnapshot};
use crate::core::{spawn, Lock};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const RESTORE_DELAY: Duration = Duration::from_millis(350);
const MODIFIER_WAIT: Duration = Duration::from_millis(1000);
/// How long a program may take to ask for the text after Ctrl+V.
const CONFIRM_WAIT: Duration = Duration::from_millis(600);
/// The error of a paste nobody asked the clipboard for: the text stays on the clipboard, and is in History.
pub const UNCONFIRMED_NOTE: &str =
    "Not confirmed. Press Ctrl+V yourself; the text is on the clipboard.";
/// Hands-free takes follow each other: a paste into the same window within this gets a leading space.
const JOIN_WITHIN: Duration = Duration::from_secs(30);

/// What `paste` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Ctrl+V was sent; the window the text went to, if known.
    Pasted(Option<isize>),
    /// The focus is not on a text field: nothing was sent or put on the clipboard.
    Held,
}

/// The OS side of pasting; faked in tests.
pub trait Clip: Send + Sync + 'static {
    fn field(&self) -> Field {
        Field::Unknown
    }
    fn wait_modifiers_released(&self) -> bool;
    /// The window the text goes to (foreground just before Ctrl+V).
    fn target(&self) -> Option<isize> {
        None
    }
    fn snapshot(&self) -> Result<ClipboardSnapshot, String>;
    /// Put the text; `true`: delay-rendered, so `requested` can tell whether a program asked for it.
    fn set_text(&self, text: &str) -> Result<bool, String>;
    /// A program asked for the delay-rendered text (waits up to `CONFIRM_WAIT` for it).
    fn requested(&self) -> bool;
    fn send_paste(&self) -> Result<(), String>;
    fn restore(&self, snapshot: ClipboardSnapshot) -> Result<(), String>;
}

struct System;

impl Clip for System {
    fn field(&self) -> Field {
        focus::field_now()
    }
    fn wait_modifiers_released(&self) -> bool {
        platform::wait_modifiers_released(MODIFIER_WAIT)
    }
    fn target(&self) -> Option<isize> {
        platform::foreground_window()
    }
    fn snapshot(&self) -> Result<ClipboardSnapshot, String> {
        platform::clipboard_snapshot()
    }
    fn set_text(&self, text: &str) -> Result<bool, String> {
        platform::clipboard_set_text(text)
    }
    fn requested(&self) -> bool {
        platform::clipboard_text_requested(CONFIRM_WAIT)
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
    /// The last paste: window, when, and whether its text ended in whitespace.
    last: Mutex<Option<(isize, Instant, bool)>>,
}

impl<C: Clip> Paster<C> {
    pub fn new(clip: C, delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            clip,
            delay,
            pending: Mutex::new(None),
            generation: AtomicU64::new(0),
            last: Mutex::new(None),
        })
    }

    /// Restore and log the outcome (ids and names only, never content).
    fn restore(&self, snapshot: ClipboardSnapshot) {
        let n = snapshot.formats.len();
        let missing = (!snapshot.complete()).then(|| platform::describe_formats(&snapshot.missing));
        match (self.clip.restore(snapshot), missing) {
            (Ok(()), None) => log::debug!("paste: restored {n} formats"),
            (Ok(()), Some(m)) => log::info!("paste: restored {n} formats, not copied [{m}]"),
            (Err(e), _) => log::warn!("paste: restore failed: {e}"),
        }
    }

    /// The paste of a dictation: held when the focus is on something that takes no text.
    pub fn paste(self: &Arc<Self>, text: &str) -> Result<Delivery, String> {
        let asked = Instant::now();
        let field = self.clip.field();
        log::info!("paste: focus {field:?} in {:?}", asked.elapsed());
        if field == Field::NotText {
            log::info!("paste: held, the focus is not on a text field");
            return Ok(Delivery::Held);
        }
        self.paste_now(text).map(Delivery::Pasted)
    }

    /// Paste without asking where the focus is (the user said where: a hotkey, a text field that just got
    /// focus). Returns the window the text went to, if known; `UNCONFIRMED_NOTE` when no program asked for it.
    pub fn paste_now(self: &Arc<Self>, text: &str) -> Result<Option<isize>, String> {
        if !self.clip.wait_modifiers_released() {
            log::warn!("paste: modifier keys still held after 1 s, pasting anyway");
        }
        // Held across set and send so a pending restore cannot run in between.
        let mut pending = self.pending.locked();
        let original = match pending.take() {
            Some((_, snapshot)) => Some(snapshot),
            None => match self.clip.snapshot() {
                Ok(s) if s.formats.is_empty() && !s.missing.is_empty() => {
                    log::warn!("paste: nothing on the clipboard could be copied; it will keep the dictated text");
                    None
                }
                Ok(s) => Some(s),
                Err(e) => {
                    log::warn!(
                        "paste: no clipboard snapshot ({e}); it will keep the dictated text"
                    );
                    None
                }
            },
        };
        let target = self.clip.target();
        let joined = target.is_some_and(|t| {
            self.last
                .locked()
                .is_some_and(|(w, at, ws)| w == t && !ws && at.elapsed() < JOIN_WITHIN)
        });
        let out = if joined {
            format!(" {text}")
        } else {
            text.to_string()
        };
        let sent = self
            .clip
            .set_text(&out)
            .and_then(|delayed| self.clip.send_paste().map(|()| delayed));
        let delayed = match sent {
            Ok(d) => d,
            Err(e) => {
                if let Some(o) = original {
                    self.restore(o);
                }
                return Err(e);
            }
        };
        // Before the restore is even scheduled: it must not take the text away from a slow program.
        let confirmed = !delayed || self.clip.requested();
        if !confirmed {
            // The text stays on the clipboard (no restore): the user can press Ctrl+V in the program that
            // ignored ours. Their old clipboard is given up for it.
            log::warn!("paste: no program asked for the text within {CONFIRM_WAIT:?}");
            return Err(UNCONFIRMED_NOTE.to_string());
        }
        *self.last.locked() =
            target.map(|t| (t, Instant::now(), text.ends_with(char::is_whitespace)));
        let result = Ok(target);
        let Some(original) = original else {
            return result;
        };
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        *pending = Some((generation, original));
        drop(pending);
        let me = self.clone();
        let restore = move || {
            std::thread::sleep(me.delay);
            // Held during the restore (it retries while the clipboard is
            // busy): a paste meanwhile then snapshots the restored original.
            let mut pending = me.pending.locked();
            if pending.as_ref().is_some_and(|(g, _)| *g == generation) {
                let (_, snapshot) = pending.take().expect("checked");
                me.restore(snapshot);
            } else {
                log::debug!("paste: restore skipped: newer paste");
            }
        };
        if let Err(e) = spawn("clipboard-restore", restore) {
            log::warn!("paste: cannot spawn restore thread ({e}); the next paste restores");
        }
        result
    }
}

fn system() -> &'static Arc<Paster<System>> {
    static PASTER: OnceLock<Arc<Paster<System>>> = OnceLock::new();
    PASTER.get_or_init(|| Paster::new(System, RESTORE_DELAY))
}

/// The one paste path of a dictation.
pub fn paste(text: &str) -> Result<Delivery, String> {
    system().paste(text)
}

/// The same path without the focus check. `Ok(target)` names the window the text went to.
pub fn paste_now(text: &str) -> Result<Option<isize>, String> {
    system().paste_now(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    type Formats = Vec<(u32, Vec<u8>)>;

    /// Clipboard with some readable formats and some listed but unreadable
    /// ones; snapshot and restore copy the readable ones.
    #[derive(Default)]
    struct Fake {
        field: Field,
        /// Calls that touch the clipboard or the keyboard.
        touched: Mutex<usize>,
        formats: Mutex<Formats>,
        unreadable: Mutex<Vec<(u32, &'static str)>>,
        snapshot_fails: bool,
        paste_fails: bool,
        restores: Mutex<usize>,
        target: Mutex<Option<isize>>,
        /// `set_text` delay-renders (false: it could not be set up and puts the text at once).
        delayed: bool,
        /// A program asks for the delay-rendered text after Ctrl+V.
        asked: AtomicBool,
        /// The order of set, send, wait for the request, restore.
        order: Mutex<Vec<&'static str>>,
    }

    impl Clip for Fake {
        fn field(&self) -> Field {
            self.field
        }
        fn wait_modifiers_released(&self) -> bool {
            *self.touched.lock().unwrap() += 1;
            true
        }
        fn target(&self) -> Option<isize> {
            *self.target.lock().unwrap()
        }
        fn snapshot(&self) -> Result<ClipboardSnapshot, String> {
            *self.touched.lock().unwrap() += 1;
            if self.snapshot_fails {
                return Err("busy".into());
            }
            let formats = self.formats.lock().unwrap().clone();
            let missing = self.unreadable.lock().unwrap().clone();
            Ok(ClipboardSnapshot {
                listed: formats.len() + missing.len(),
                formats,
                missing,
            })
        }
        fn set_text(&self, text: &str) -> Result<bool, String> {
            *self.touched.lock().unwrap() += 1;
            self.order.lock().unwrap().push("set");
            *self.formats.lock().unwrap() = vec![(13, text.as_bytes().to_vec())];
            self.unreadable.lock().unwrap().clear();
            Ok(self.delayed)
        }
        fn requested(&self) -> bool {
            self.order.lock().unwrap().push("wait");
            self.asked.load(Ordering::Relaxed)
        }
        fn send_paste(&self) -> Result<(), String> {
            *self.touched.lock().unwrap() += 1;
            self.order.lock().unwrap().push("send");
            if self.paste_fails {
                Err("blocked".into())
            } else {
                Ok(())
            }
        }
        fn restore(&self, s: ClipboardSnapshot) -> Result<(), String> {
            self.order.lock().unwrap().push("restore");
            *self.restores.lock().unwrap() += 1;
            *self.formats.lock().unwrap() = s.formats;
            Ok(())
        }
    }

    /// The user's clipboard is one text, "user".
    fn fake(f: Fake) -> Arc<Paster<Fake>> {
        *f.formats.lock().unwrap() = vec![(13, b"user".to_vec())];
        Paster::new(f, Duration::from_millis(60))
    }

    /// A clipboard of `formats` plus unreadable ones.
    fn holding(formats: Formats, unreadable: Vec<(u32, &'static str)>) -> Arc<Paster<Fake>> {
        let f = Fake::default();
        *f.formats.lock().unwrap() = formats;
        *f.unreadable.lock().unwrap() = unreadable;
        Paster::new(f, Duration::from_millis(60))
    }

    fn text(p: &Paster<Fake>) -> String {
        let formats = p.clip.formats.lock().unwrap();
        let text = formats.iter().find(|(f, _)| *f == 13);
        text.map(|(_, b)| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default()
    }

    #[test]
    fn no_text_field_holds_the_paste_and_touches_nothing() {
        let p = fake(Fake {
            field: Field::NotText,
            ..Fake::default()
        });
        assert_eq!(p.paste("one"), Ok(Delivery::Held));
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(text(&p), "user", "the clipboard is as it was");
        assert_eq!(
            *p.clip.touched.lock().unwrap(),
            0,
            "no snapshot, clipboard, keys"
        );
        assert_eq!(*p.clip.restores.lock().unwrap(), 0);
    }

    #[test]
    fn a_text_field_a_password_and_an_unknown_focus_are_pasted() {
        for field in [Field::Text, Field::Password, Field::Unknown] {
            let p = fake(Fake {
                field,
                ..Fake::default()
            });
            assert_eq!(p.paste("one"), Ok(Delivery::Pasted(None)), "{field:?}");
            assert_eq!(text(&p), "one", "{field:?}");
        }
    }

    #[test]
    fn paste_now_does_not_ask_where_the_focus_is() {
        let p = fake(Fake {
            field: Field::NotText,
            ..Fake::default()
        });
        assert_eq!(p.paste_now("one"), Ok(None));
        assert_eq!(text(&p), "one");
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
    fn nothing_copied_is_never_restored() {
        let p = holding(vec![], vec![(49_000, "null"), (14, "handle")]);
        p.paste("one").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(text(&p), "one");
        assert_eq!(*p.clip.restores.lock().unwrap(), 0);
    }

    #[test]
    fn explorer_copy_with_unreadable_format_restores_the_readable_ones() {
        // CF_UNICODETEXT 13, CF_TEXT 1, CF_OEMTEXT 7, CF_LOCALE 16, CF_HDROP
        // 15, "Shell IDList Array"; one delay-rendered format returned NULL.
        let original: Formats = vec![
            (13, b"C\0:\0".to_vec()),
            (1, b"C:".to_vec()),
            (7, b"C:".to_vec()),
            (16, vec![7, 4, 0, 0]),
            (15, b"hdrop".to_vec()),
            (49_161, b"shell-ida".to_vec()),
        ];
        let p = holding(original.clone(), vec![(49_300, "null")]);
        p.paste("dictated").unwrap();
        assert_eq!(text(&p), "dictated");
        std::thread::sleep(Duration::from_millis(200));
        let back = p.clip.formats.lock().unwrap().clone();
        assert_eq!(back, original);
        assert!(!back.iter().any(|(_, b)| b == b"dictated"));
        assert_eq!(*p.clip.restores.lock().unwrap(), 1);
    }

    #[test]
    fn an_image_comes_back_even_with_an_unreadable_format() {
        // CF_DIB 8, CF_DIBV5 17, registered "PNG"; bitmap is synthesized.
        let original: Formats = vec![(8, vec![1; 64]), (17, vec![2; 64]), (49_400, vec![3; 64])];
        let p = holding(original.clone(), vec![(49_300, "null")]);
        p.paste("dictated").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(*p.clip.formats.lock().unwrap(), original);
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

    #[test]
    fn a_program_asking_for_the_text_confirms_the_paste() {
        let p = fake(Fake {
            delayed: true,
            asked: AtomicBool::new(true),
            ..Fake::default()
        });
        into_window(&p, 1);
        assert_eq!(p.paste("one"), Ok(Delivery::Pasted(Some(1))));
        assert!(p.last.locked().is_some(), "the paste counts for the join");
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(text(&p), "user");
    }

    #[test]
    fn nobody_asking_is_an_unconfirmed_paste_and_the_text_stays_on_the_clipboard() {
        let p = fake(Fake {
            delayed: true,
            asked: AtomicBool::new(false),
            ..Fake::default()
        });
        into_window(&p, 1);
        assert_eq!(p.paste("one"), Err(UNCONFIRMED_NOTE.to_string()));
        assert!(
            p.last.locked().is_none(),
            "nothing landed: no joining space"
        );
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(text(&p), "one", "the user can press Ctrl+V themselves");
        // The next paste into the same window is not joined to the lost one.
        p.clip.order.lock().unwrap().clear();
        p.clip.asked.store(true, Ordering::Relaxed);
        assert_eq!(p.paste("two"), Ok(Delivery::Pasted(Some(1))));
        assert_eq!(text(&p), "two", "no leading space");
    }

    #[test]
    fn delayed_rendering_that_cannot_be_set_up_counts_as_pasted() {
        // `set_text` put the text at once (false): no request to wait for, never worse than before.
        let p = fake(Fake {
            delayed: false,
            asked: AtomicBool::new(false),
            ..Fake::default()
        });
        assert_eq!(p.paste("one"), Ok(Delivery::Pasted(None)));
        assert!(
            !p.clip.order.lock().unwrap().contains(&"wait"),
            "it did not wait for a request"
        );
    }

    #[test]
    fn the_restore_runs_after_the_wait_for_the_request_and_not_at_all_without_one() {
        for (asked, order) in [
            (true, vec!["set", "send", "wait", "restore"]),
            (false, vec!["set", "send", "wait"]),
        ] {
            let p = fake(Fake {
                delayed: true,
                asked: AtomicBool::new(asked),
                ..Fake::default()
            });
            let _ = p.paste("one");
            std::thread::sleep(Duration::from_millis(200));
            assert_eq!(*p.clip.order.lock().unwrap(), order, "asked: {asked}");
        }
    }

    #[test]
    fn a_failed_keystroke_does_not_wait_for_a_request() {
        let p = fake(Fake {
            delayed: true,
            paste_fails: true,
            ..Fake::default()
        });
        assert_eq!(p.paste("one"), Err("blocked".to_string()));
        assert_eq!(*p.clip.order.lock().unwrap(), ["set", "send", "restore"]);
    }

    fn into_window(p: &Paster<Fake>, w: isize) {
        *p.clip.target.lock().unwrap() = Some(w);
    }

    #[test]
    fn same_window_within_30_s_gets_a_leading_space() {
        let p = fake(Fake::default());
        into_window(&p, 1);
        p.paste_now("one").unwrap();
        assert_eq!(text(&p), "one", "the first paste has none");
        p.paste_now("two").unwrap();
        assert_eq!(text(&p), " two");
    }

    #[test]
    fn no_space_for_another_window_an_old_paste_or_ending_whitespace() {
        let p = fake(Fake::default());
        into_window(&p, 1);
        p.paste_now("one").unwrap();
        into_window(&p, 2);
        p.paste_now("two").unwrap();
        assert_eq!(text(&p), "two", "other window");
        // older than 30 s
        into_window(&p, 2);
        let old = Instant::now().checked_sub(Duration::from_secs(31)).unwrap();
        *p.last.locked() = Some((2, old, false));
        p.paste_now("three").unwrap();
        assert_eq!(text(&p), "three", "too old");
        for end in [
            "four ", "four
",
        ] {
            p.paste_now(end).unwrap();
            p.paste_now("five").unwrap();
            assert_eq!(text(&p), "five", "after {end:?}");
        }
    }

    #[test]
    fn an_unknown_window_gets_no_space() {
        let p = fake(Fake::default());
        p.paste_now("one").unwrap();
        p.paste_now("two").unwrap();
        assert_eq!(text(&p), "two");
    }

    /// The clipboard is shared: its tests run one at a time, or one restores
    /// what the other just put there.
    static CLIPBOARD: Mutex<()> = Mutex::new(());

    /// The text we put on the clipboard must stay out of Win+V history, Cloud
    /// Clipboard and clipboard managers (their "do not record" formats), and
    /// the user's own content must come back. Skips when the current clipboard
    /// cannot be restored completely.
    #[test]
    #[ignore]
    fn clipboard_text_carries_the_do_not_record_formats() {
        let _one_at_a_time = CLIPBOARD.locked();
        let original = platform::clipboard_snapshot().unwrap();
        if !original.complete() {
            println!("partial restore: not copied {:?}", original.missing);
        }
        platform::clipboard_set_text("dictated").unwrap();
        let get = platform::test_clipboard::get_named;
        let text = platform::test_clipboard::get_text();
        let monitor = get("ExcludeClipboardContentFromMonitorProcessing");
        let history = get("CanIncludeInClipboardHistory");
        let cloud = get("CanUploadToCloudClipboard");
        platform::clipboard_restore(original.clone()).unwrap();
        assert_eq!(text.as_deref(), Some("dictated"));
        assert!(monitor.is_some(), "monitor exclusion missing");
        assert_eq!(history.as_deref(), Some(&[0u8, 0, 0, 0][..]), "history");
        assert_eq!(cloud.as_deref(), Some(&[0u8, 0, 0, 0][..]), "cloud");
        // The restore is exact for what was copied, and nothing of ours.
        let back = platform::clipboard_snapshot().unwrap();
        assert_eq!(back.formats, original.formats);
    }

    /// Needs a desktop session with a clipboard: `cargo test -- --ignored clipboard`.
    #[test]
    #[ignore]
    fn clipboard_round_trip() {
        let _one_at_a_time = CLIPBOARD.locked();
        let original = platform::clipboard_snapshot().unwrap();
        platform::clipboard_set_text("before äöü").unwrap();
        let snap = platform::clipboard_snapshot().unwrap();
        assert!(snap.complete());
        platform::clipboard_set_text("dictated").unwrap();
        assert_eq!(
            platform::test_clipboard::get_text().as_deref(),
            Some("dictated")
        );
        platform::clipboard_restore(snap).unwrap();
        assert_eq!(
            platform::test_clipboard::get_text().as_deref(),
            Some("before äöü")
        );
        platform::clipboard_restore(original).unwrap();
    }
}
