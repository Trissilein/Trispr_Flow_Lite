//! Everything OS-specific, behind one set of names (a macOS sibling file
//! later). Decisions that need no OS call live here, tested without a desktop.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;
#[cfg(windows)]
mod stats;
#[cfg(windows)]
pub use self::stats::system_stats;

use serde::Serialize;

/// `system_stats`: VRAM of the main GPU and this app's share, private
/// working set of the app and its children; `None` where Windows did not say.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SystemStats {
    /// The hardware adapter with the most dedicated memory.
    pub gpu: Option<String>,
    pub vram_total_mb: Option<u64>,
    pub vram_used_mb: Option<u64>,
    pub vram_app_mb: u64,
    pub ram_app_mb: Option<f64>,
    pub processes: Vec<ProcessStats>,
    pub ms: u64,
}

/// One hardware graphics adapter (`gpu_adapters`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuAdapter {
    pub name: String,
    /// `luid_0x…_0x…`, as in the GPU performance counter names.
    pub luid: String,
    /// Dedicated video memory in bytes.
    pub vram: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProcessStats {
    pub pid: u32,
    pub name: String,
    pub ram_mb: Option<f64>,
    pub vram_mb: u64,
}

/// `root` and every process below it, from (pid, parent) pairs. A reused
/// parent pid cannot loop.
pub fn descendants(root: u32, pairs: &[(u32, u32)]) -> Vec<u32> {
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let parent = out[i];
        for &(pid, pp) in pairs {
            if pp == parent && pid != parent && !out.contains(&pid) {
                out.push(pid);
            }
        }
        i += 1;
    }
    out
}

/// The adapter part of a GPU counter instance name, lower case.
pub fn gpu_luid(high: u32, low: u32) -> String {
    format!("luid_0x{high:08x}_0x{low:08x}")
}

/// The pid in a "GPU Process Memory" instance (`pid_1234_luid_..._phys_0`).
pub fn pdh_pid(instance: &str) -> Option<u32> {
    instance
        .strip_prefix("pid_")?
        .split('_')
        .next()?
        .parse()
        .ok()
}

/// Bytes of working-set entries without the shared bit (bit 8), 4 KB pages.
pub fn private_bytes(entries: &[usize]) -> u64 {
    entries.iter().filter(|e| *e & (1 << 8) == 0).count() as u64 * 4096
}

/// Copy of the clipboard. What could not be copied is in `missing`; a
/// restore still puts back what was copied (Explorer's delay-rendered formats
/// often cannot be read, the path and the text next to them can).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipboardSnapshot {
    pub formats: Vec<(u32, Vec<u8>)>,
    /// Formats the clipboard listed, OLE plumbing not counted.
    pub listed: usize,
    /// Listed formats not copied, with why: "handle", "null", "size", "lock".
    pub missing: Vec<(u32, &'static str)>,
}

impl ClipboardSnapshot {
    pub fn complete(&self) -> bool {
        self.missing.is_empty()
    }
}

/// Windows formats held as GDI handles, not HGLOBAL; they cannot be copied.
pub const HANDLE_FORMATS: &[u32] = &[2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8E];
const CF_BITMAP: u32 = 2;
const CF_PALETTE: u32 = 9;
const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;

/// OLE's bookkeeping formats; they point into the source app's live data
/// object, so restoring them is wrong and they never count as missing.
pub fn is_ole_plumbing(name: &str) -> bool {
    matches!(name, "DataObject" | "Ole Private Data")
}

/// Bitmap and palette are not missing when a DIB was copied: Windows
/// synthesizes them again from it.
pub fn without_synthesized(
    missing: Vec<(u32, &'static str)>,
    copied: &[u32],
) -> Vec<(u32, &'static str)> {
    let has_dib = copied.contains(&CF_DIB) || copied.contains(&CF_DIBV5);
    missing
        .into_iter()
        .filter(|(f, _)| !(has_dib && matches!(*f, CF_BITMAP | CF_PALETTE)))
        .collect()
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

/// `open_url` opens only this: https, no spaces or quotes (the shell would
/// split them), nothing that could name a local program.
pub fn is_web_page(url: &str) -> bool {
    url.strip_prefix("https://")
        .is_some_and(|r| !r.is_empty() && !r.contains(|c: char| c.is_whitespace() || c == '"'))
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
    fn bitmap_and_palette_are_not_missing_when_a_dib_was_copied() {
        let missing = vec![(2, "handle"), (9, "handle"), (49_000, "null")];
        assert_eq!(
            without_synthesized(missing.clone(), &[8, 17]),
            vec![(49_000, "null")]
        );
        assert_eq!(without_synthesized(missing.clone(), &[13]), missing);
        assert!(without_synthesized(vec![(2, "handle")], &[17]).is_empty());
    }

    #[test]
    fn ole_plumbing_is_dropped_files_and_text_are_kept() {
        assert!(is_ole_plumbing("DataObject"));
        assert!(is_ole_plumbing("Ole Private Data"));
        // CF_HDROP (15) and CF_UNICODETEXT (13) have no registered name.
        assert!(!is_ole_plumbing(""));
        assert!(!is_ole_plumbing("Shell IDList Array"));
        assert!(!is_ole_plumbing("PNG"));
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
    fn process_tree_and_counter_names() {
        // 1 -> 2 -> 4, 1 -> 3; 5 is foreign; 6 claims to be its own parent.
        let pairs = [(2, 1), (3, 1), (4, 2), (5, 9), (6, 6), (1, 6)];
        assert_eq!(descendants(1, &pairs), vec![1, 2, 3, 4]);
        assert_eq!(descendants(6, &pairs), vec![6, 1, 2, 3, 4]);
        assert_eq!(
            pdh_pid("pid_1234_luid_0x00000000_0x0000D1A2_phys_0"),
            Some(1234)
        );
        assert_eq!(pdh_pid("luid_0x00000000_0x0000D1A2_phys_0"), None);
        assert_eq!(gpu_luid(0, 0xD1A2), "luid_0x00000000_0x0000d1a2");
        assert_eq!(
            private_bytes(&[0x1000, 0x2000 | (1 << 8), 0x3000 | 5]),
            8192
        );
    }

    /// Real machine: the reading must name a GPU, its memory and this test's RAM.
    #[cfg(windows)]
    #[test]
    fn system_stats_reads_this_machine() {
        let s = system_stats();
        println!("{s:?}");
        assert_eq!(s.processes[0].pid, std::process::id());
        assert!(s.ram_app_mb.is_some_and(|mb| mb > 0.0), "{s:?}");
        // A runner without a GPU reports the software adapter with no memory.
        let soft = s.gpu.as_ref().is_none_or(|g| g.contains("Basic Render"));
        if !soft {
            assert!(s.vram_total_mb.is_some_and(|mb| mb > 0));
        }
    }

    /// Refused before anything is touched: `is_dir` on a UNC path would
    /// already connect to that machine.
    #[cfg(windows)]
    #[test]
    fn a_network_folder_is_not_opened() {
        let e = open_folder(std::path::Path::new(r"\\localhost\c$")).unwrap_err();
        assert_eq!(e, crate::core::paths::NETWORK_REFUSED);
    }

    #[test]
    fn only_https_pages_are_opened() {
        assert!(is_web_page("https://huggingface.co/a/b/blob/main/x.gguf"));
        for bad in [
            "http://x.org",
            "file:///C:/x.exe",
            "C:\\x.exe",
            "https://",
            "https://x.org/a b",
            "https://x\"y",
        ] {
            assert!(!is_web_page(bad), "{bad}");
        }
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
