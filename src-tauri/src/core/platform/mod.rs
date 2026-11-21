//! Everything OS-specific sits behind this module so macOS can follow later
//! with a sibling file and the same function names. Decisions that need no
//! OS call live here and are tested without a desktop.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

/// Copy of the clipboard. `complete` is false when a format could not be
/// copied; such a snapshot must never be restored (restore empties first).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipboardSnapshot {
    pub formats: Vec<(u32, Vec<u8>)>,
    pub complete: bool,
}

/// Windows formats held as GDI handles, not HGLOBAL; they cannot be copied.
pub const HANDLE_FORMATS: &[u32] = &[2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8E];
const CF_BITMAP: u32 = 2;
const CF_PALETTE: u32 = 9;
const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;

/// A snapshot is complete when every listed format was copied, except
/// bitmap and palette, which Windows synthesizes again from a copied DIB.
pub fn snapshot_complete(listed: &[u32], copied: &[u32]) -> bool {
    let has_dib = copied.contains(&CF_DIB) || copied.contains(&CF_DIBV5);
    listed
        .iter()
        .all(|f| copied.contains(f) || (has_dib && matches!(*f, CF_BITMAP | CF_PALETTE)))
}

/// Ctrl+V is sent as Ctrl down, V down, V up, Ctrl up. When Windows accepted
/// only the first `sent` of them, these key-ups release what is still held.
pub fn release_after_partial_paste(sent: u32) -> &'static [Key] {
    match sent {
        1 | 3 => &[Key::CtrlUp],
        2 => &[Key::VUp, Key::CtrlUp],
        _ => &[],
    }
}

/// What to do with the autostart entry so that it matches the setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Autostart {
    Keep,
    Write(String),
    Delete,
}

/// `exe` is this program; the entry starts it quoted. An entry that points
/// elsewhere (moved or reinstalled app) is rewritten.
pub fn autostart_plan(want: bool, current: Option<&str>, exe: &str) -> Autostart {
    let command = format!("\"{exe}\"");
    match (want, current) {
        (true, Some(c)) if c == command => Autostart::Keep,
        (true, _) => Autostart::Write(command),
        (false, Some(_)) => Autostart::Delete,
        (false, None) => Autostart::Keep,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    VUp,
    CtrlUp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_only_when_every_format_was_copied() {
        assert!(snapshot_complete(&[13, 1, 7], &[13, 1, 7]));
        // Text fine, but a metafile (handle) was listed: incomplete.
        assert!(!snapshot_complete(&[13, 14], &[13]));
        // GetClipboardData failed or the size cap was hit for one format.
        assert!(!snapshot_complete(&[13, 49_000], &[13]));
        // Bitmap and palette come back from the DIB.
        assert!(snapshot_complete(&[8, 2, 9, 17], &[8, 17]));
        assert!(!snapshot_complete(&[2], &[]));
        assert!(snapshot_complete(&[], &[]));
    }

    #[test]
    fn autostart_follows_the_setting_and_the_exe() {
        let exe = r"C:\Users\x\AppData\Local\Trispr Flow Lite\trispr-flow-lite.exe";
        let cmd = format!("\"{exe}\"");
        assert_eq!(
            autostart_plan(true, None, exe),
            Autostart::Write(cmd.clone())
        );
        assert_eq!(autostart_plan(true, Some(&cmd), exe), Autostart::Keep);
        assert_eq!(
            autostart_plan(true, Some(r"D:\old\trispr-flow-lite.exe"), exe),
            Autostart::Write(cmd.clone()),
            "moved app: entry follows"
        );
        assert_eq!(autostart_plan(false, Some(&cmd), exe), Autostart::Delete);
        assert_eq!(autostart_plan(false, None, exe), Autostart::Keep);
    }

    #[test]
    fn partial_paste_releases_held_keys() {
        assert_eq!(release_after_partial_paste(0), &[] as &[Key]);
        assert_eq!(release_after_partial_paste(1), &[Key::CtrlUp]);
        assert_eq!(release_after_partial_paste(2), &[Key::VUp, Key::CtrlUp]);
        assert_eq!(release_after_partial_paste(3), &[Key::CtrlUp]);
        assert_eq!(release_after_partial_paste(4), &[] as &[Key]);
    }
}
