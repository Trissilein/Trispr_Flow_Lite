//! Data-loss guardrails (2026-11-27: an upgrade erased a user's history and settings).
//!
//! `backup`: a copy of what cannot be rebuilt (`settings.json`, `history\`) in `<data folder>.backup\<stamp>\`, next to
//! the data folder and not inside it. Made when the app starts, at the start of `--setup` and of "Check and repair",
//! before anything of that run writes. The newest 5 are kept, plus the fullest one: five starts after a wipe must not
//! push the last good copy out. Nothing is copied when nothing changed since the last copy (names, sizes and times).
//! Restoring is by hand: copy the files back (README, "Uninstall and backup").
//!
//! `hold` / `app_running`: the running app keeps `<data folder>\app.lock` open without sharing; `--setup` asks it
//! (it never writes settings.json under a running app, whose memory would win at its next save).

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Backups kept, not counting the fullest one.
pub const KEEP: usize = 5;
const LOCK: &str = "app.lock";

/// `<data folder>.backup`, a sibling of the data folder.
pub fn backup_dir(data: &Path) -> PathBuf {
    let mut name = data.file_name().unwrap_or_default().to_os_string();
    name.push(".backup");
    data.with_file_name(name)
}

/// What a backup holds: `settings.json` and the files of `history\`, as (relative name, path), sorted.
fn sources(data: &Path) -> Vec<(String, PathBuf)> {
    let mut v = vec![("settings.json".to_string(), data.join("settings.json"))];
    let files = std::fs::read_dir(data.join("history"))
        .into_iter()
        .flatten()
        .flatten();
    v.extend(files.map(|f| {
        (
            format!("history/{}", f.file_name().to_string_lossy()),
            f.path(),
        )
    }));
    v.retain(|(_, p)| std::fs::metadata(p).is_ok_and(|m| m.is_file()));
    v.sort();
    v
}

/// One line per file: name, size, time. Equal text = nothing changed.
fn signature(files: &[(String, PathBuf)]) -> String {
    let mut s = String::new();
    for (name, path) in files {
        let m = std::fs::metadata(path).ok();
        let ms = m.as_ref().and_then(|m| m.modified().ok()).map_or(0, |t| {
            t.duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis())
        });
        s.push_str(&format!("{name}|{}|{ms}\n", m.map_or(0, |m| m.len())));
    }
    s
}

/// `YYYYMMDD-HHMMSS` (UTC) of a Unix time in ms: sorts by date.
pub fn stamp(ms: u64) -> String {
    let (days, t) = ((ms / 1000 / 86_400) as i64, ms / 1000 % 86_400);
    let (z, era) = (days + 719_468, (days + 719_468).div_euclid(146_097));
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}

/// Bytes of the files in a backup folder.
fn size(dir: &Path) -> u64 {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let sub = std::fs::read_dir(dir.join("history"))
        .into_iter()
        .flatten()
        .flatten();
    files
        .chain(sub)
        .filter_map(|f| f.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// The finished backups in `root` (not the ones still being written), oldest first.
pub fn backups(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.is_dir() && !p.extension().is_some_and(|e| e == "tmp"))
        .collect();
    v.sort();
    v
}

/// Copy `settings.json` and `history\` to a new backup folder; `Ok(None)` when there is nothing to copy or nothing
/// changed. Failure is reported, never fatal: a backup that cannot be made must not stop the app.
pub fn backup(data: &Path, now_ms: u64) -> Result<Option<PathBuf>, String> {
    let files = sources(data);
    if files.is_empty() {
        return Ok(None);
    }
    let root = backup_dir(data);
    let mut done = backups(&root);
    let sig = signature(&files);
    if done
        .last()
        .is_some_and(|d| std::fs::read_to_string(d.join("sig.txt")).is_ok_and(|s| s == sig))
    {
        return Ok(None);
    }
    let (target, tmp) = (
        root.join(stamp(now_ms)),
        root.join(format!("{}.tmp", stamp(now_ms))),
    );
    let _ = std::fs::remove_dir_all(&tmp);
    let io = |what: &str, e: std::io::Error| {
        format!("backup: {what}: {}", crate::core::errors::io_reason(&e))
    };
    std::fs::create_dir_all(tmp.join("history")).map_err(|e| io("folder", e))?;
    for (name, path) in &files {
        std::fs::copy(path, tmp.join(name)).map_err(|e| io(name, e))?;
    }
    std::fs::write(tmp.join("sig.txt"), &sig).map_err(|e| io("signature", e))?;
    std::fs::rename(&tmp, &target).map_err(|e| io("rename", e))?;
    // Prune: older than the newest KEEP, except the fullest.
    done.push(target.clone());
    let fullest = done.iter().max_by_key(|d| (size(d), (*d).clone())).cloned();
    let excess = done.len().saturating_sub(KEEP);
    for old in done
        .iter()
        .filter(|d| Some(*d) != fullest.as_ref())
        .take(excess)
    {
        let _ = std::fs::remove_dir_all(old);
    }
    log::info!(
        "backup: {} files copied to {}",
        files.len(),
        target.display()
    );
    Ok(Some(target))
}

/// `backup` for the start of a run: the result goes to the log only.
pub fn backup_now(data: &Path) {
    if let Err(e) = backup(data, crate::core::unix_ms()) {
        log::warn!("{e}");
    }
}

static HELD: OnceLock<File> = OnceLock::new();

/// Keep `app.lock` open (no sharing) until the process ends. False when another process has it.
pub fn hold(data: &Path) -> bool {
    let Some(f) = open_exclusive(data, true) else {
        return false;
    };
    HELD.set(f).is_ok()
}

/// Another process holds `app.lock` of this data folder: the app is running.
pub fn app_running(data: &Path) -> bool {
    let lock = data.join(LOCK);
    lock.exists() && open_exclusive(data, false).is_none()
}

#[cfg(windows)]
fn open_exclusive(data: &Path, create: bool) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt;
    if create {
        let _ = std::fs::create_dir_all(data);
    }
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .share_mode(0)
        .open(data.join(LOCK))
        .ok()
}

#[cfg(not(windows))]
fn open_exclusive(_: &Path, _: bool) -> Option<File> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tfl-guard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(backup_dir(&d));
        std::fs::create_dir_all(d.join("history")).unwrap();
        d
    }

    fn write(d: &Path, settings: &str, month: &str) {
        std::fs::write(d.join("settings.json"), settings).unwrap();
        std::fs::write(
            d.join("history").join("history-2026-11-November.jsonl"),
            month,
        )
        .unwrap();
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(backup_dir(d))
            .unwrap()
            .flatten()
            .map(|f| f.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn stamp_reads_as_a_date() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_795_264_215_000), "20261121-123015");
    }

    /// The copy sits outside the data folder, is byte-identical, and a run without a change makes no new one.
    #[test]
    fn backup_is_a_byte_identical_copy_outside_the_data_folder() {
        let d = dir("copy");
        write(&d, "{\"a\":1}", "line one\nline two\n");
        let b = backup(&d, 1_000_000).unwrap().unwrap();
        assert!(b.starts_with(backup_dir(&d)) && !b.starts_with(&d));
        assert_eq!(
            std::fs::read(b.join("settings.json")).unwrap(),
            std::fs::read(d.join("settings.json")).unwrap()
        );
        let f = "history/history-2026-11-November.jsonl";
        assert_eq!(
            std::fs::read(b.join(f)).unwrap(),
            std::fs::read(d.join(f)).unwrap()
        );
        assert_eq!(
            backup(&d, 2_000_000).unwrap(),
            None,
            "unchanged: no second copy"
        );
        assert_eq!(names(&d).len(), 1);
        assert_eq!(
            backup(&dir("empty"), 1).unwrap(),
            None,
            "nothing to copy: nothing made"
        );
    }

    /// The 6th backup removes the oldest; the fullest one stays whatever its age.
    #[test]
    fn only_the_last_five_stay_and_the_fullest_is_never_the_one_that_goes() {
        let d = dir("keep");
        for i in 1..=6u64 {
            write(&d, &format!("{{\"n\":{i}}}"), &"x".repeat(100 * i as usize));
            backup(&d, i * 86_400_000).unwrap().unwrap();
        }
        let n = names(&d);
        assert_eq!(n.len(), 5);
        assert!(!n.contains(&stamp(86_400_000)), "oldest dropped: {n:?}");
        assert!(n.contains(&stamp(6 * 86_400_000)));
        // a wiped state, five starts in a row: the full copy (6) survives
        for i in 7..=12u64 {
            write(&d, &format!("{{\"w\":{i}}}"), "");
            backup(&d, i * 86_400_000).unwrap().unwrap();
        }
        let n = names(&d);
        assert_eq!(n.len(), 5);
        assert!(
            n.contains(&stamp(6 * 86_400_000)),
            "the fullest stays: {n:?}"
        );
    }

    /// While one handle holds the lock, the data folder counts as in use; after it is gone, not.
    #[cfg(windows)]
    #[test]
    fn a_held_lock_shows_as_a_running_app() {
        let d = dir("lock");
        assert!(!app_running(&d), "no lock file: not running");
        let f = open_exclusive(&d, true).expect("first holder");
        assert!(app_running(&d));
        assert!(
            open_exclusive(&d, true).is_none(),
            "second holder is refused"
        );
        drop(f);
        assert!(!app_running(&d));
    }
}
