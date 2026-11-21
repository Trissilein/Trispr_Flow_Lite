//! One paste path: snapshot the clipboard, put the text, Ctrl+V, restore.
//!
//! Restore waits 350 ms because the target app reads the clipboard
//! asynchronously (old app, `lib.rs`). A newer paste cancels an older
//! pending restore so the user's clipboard is not overwritten by our text.

use crate::core::platform;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const RESTORE_DELAY: Duration = Duration::from_millis(350);
const MODIFIER_WAIT: Duration = Duration::from_millis(1000);

static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn paste(text: &str) -> Result<(), String> {
    if !platform::wait_modifiers_released(MODIFIER_WAIT) {
        log::warn!("paste: modifier keys still held after 1 s, pasting anyway");
    }
    let snapshot = platform::clipboard_snapshot();
    platform::clipboard_set_text(text)?;
    if let Err(e) = platform::send_ctrl_v() {
        let _ = platform::clipboard_restore(snapshot);
        return Err(e);
    }
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(RESTORE_DELAY);
        if GENERATION.load(Ordering::Acquire) == generation {
            if let Err(e) = platform::clipboard_restore(snapshot) {
                log::warn!("paste: clipboard restore failed: {e}");
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::core::platform;

    /// Needs a desktop session with a clipboard: `cargo test -- --ignored clipboard`.
    #[test]
    #[ignore]
    fn clipboard_round_trip() {
        let original = platform::clipboard_snapshot();
        platform::clipboard_set_text("before äöü").unwrap();
        let snap = platform::clipboard_snapshot();
        platform::clipboard_set_text("dictated").unwrap();
        assert_eq!(platform::clipboard_get_text().as_deref(), Some("dictated"));
        platform::clipboard_restore(snap).unwrap();
        assert_eq!(
            platform::clipboard_get_text().as_deref(),
            Some("before äöü")
        );
        platform::clipboard_restore(original).unwrap();
    }
}
