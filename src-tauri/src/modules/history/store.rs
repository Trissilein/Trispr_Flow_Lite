//! The history file: append-only JSONL, one dictation per line.
//!
//! Two kinds of line: an entry (has `text`) and a marker `{"id":N,"pasted":true}`
//! written when the paste of the newest entry succeeded. Loading skips any line
//! that does not parse (a crash can tear the last one). The file is rewritten
//! (temp file, then rename) only when it is opened and dirty, and on delete or
//! clear: never on a timer, never per dictation.
//!
//! A line that cannot be appended (disk full, file locked, no rights) is not
//! lost and not rolled back: the entry stays in memory, where the user can see
//! and copy it, and its line waits in `pending`. The next append writes the
//! waiting lines first, in order, so the file catches up; a delete or clear
//! rewrites the whole file and ends the wait. `unsaved()` tells the UI.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const FILE: &str = "history.jsonl";
pub const DEFAULT_CAP: usize = 2000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Unique and growing across runs (the pipeline's own id restarts at 1).
    pub id: u64,
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub raw: String,
    pub text: String,
    #[serde(default)]
    pub pasted: bool,
}

pub struct Store {
    path: PathBuf,
    /// Oldest first.
    entries: Vec<Entry>,
    cap: usize,
    next_id: u64,
    /// The file lacks a final newline and could not be repaired yet.
    needs_newline: bool,
    /// (pipeline id of the last `text_ready`, our id for it).
    last_run: Option<(u64, u64)>,
    /// Lines the disk has not taken yet: (is an entry, the line), oldest first.
    pending: Vec<(bool, String)>,
}

/// What loading found.
struct Loaded {
    entries: Vec<Entry>,
    /// Marker lines, unparsable lines or a missing final newline.
    dirty: bool,
    ends_clean: bool,
}

fn parse(bytes: &[u8]) -> Loaded {
    let text = String::from_utf8_lossy(bytes);
    let mut entries: Vec<Entry> = Vec::new();
    let mut dirty = false;
    for line in text.split('\n') {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            dirty = true;
            continue;
        };
        if v.get("text").is_some() {
            match serde_json::from_value::<Entry>(v) {
                Ok(e) => entries.push(e),
                Err(_) => dirty = true,
            }
        } else if let (Some(id), Some(p)) = (
            v.get("id").and_then(Value::as_u64),
            v.get("pasted").and_then(Value::as_bool),
        ) {
            dirty = true; // a marker: fold it into its entry on the next rewrite
            if let Some(e) = entries.iter_mut().rev().find(|e| e.id == id) {
                e.pasted = p;
            }
        } else {
            dirty = true;
        }
    }
    // A retry after a write that went half through can repeat a line: keep the last.
    let mut seen = std::collections::HashSet::new();
    let before = entries.len();
    entries = entries
        .into_iter()
        .rev()
        .filter(|e| seen.insert(e.id))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    dirty |= entries.len() != before;
    Loaded {
        entries,
        dirty,
        ends_clean: bytes.is_empty() || bytes.ends_with(b"\n"),
    }
}

fn lines(entries: &[Entry]) -> String {
    let mut s = String::new();
    for e in entries {
        if let Ok(l) = serde_json::to_string(e) {
            s.push_str(&l);
            s.push('\n');
        }
    }
    s
}

/// Replace the file with `entries`: write a temp file, then rename over it.
fn rewrite(path: &Path, entries: &[Entry]) -> Result<(), String> {
    let tmp = path.with_extension("jsonl.tmp");
    std::fs::write(&tmp, lines(entries)).map_err(|e| format!("history write: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("history replace: {e}")
    })
}

impl Store {
    /// Load the file (missing is fine), drop the oldest over `cap`, and tidy
    /// the file when it needs it. A file that cannot be read is an error:
    /// rewriting it would destroy what is there.
    pub fn open(path: PathBuf, cap: usize) -> Result<Store, String> {
        let cap = cap.max(1);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("history read: {e}")),
        };
        let mut loaded = parse(&bytes);
        let over = loaded.entries.len().saturating_sub(cap);
        loaded.entries.drain(..over);
        let next_id = loaded.entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        let mut store = Store {
            path,
            entries: loaded.entries,
            cap,
            next_id,
            needs_newline: !loaded.ends_clean,
            last_run: None,
            pending: Vec::new(),
        };
        if loaded.dirty || over > 0 || !loaded.ends_clean {
            match rewrite(&store.path, &store.entries) {
                Ok(()) => store.needs_newline = false,
                Err(e) => log::warn!("history: {e}; file stays as it is"),
            }
        }
        Ok(store)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn set_cap(&mut self, cap: usize) {
        self.cap = cap.max(1);
        self.trim();
    }

    /// Only memory: the file shrinks at the next start or delete.
    fn trim(&mut self) {
        let over = self.entries.len().saturating_sub(self.cap);
        self.entries.drain(..over);
    }

    /// Queue `line` and write everything that waits. On failure the lines
    /// stay queued (at most `2 * cap`: a disk that is gone for good must not
    /// grow memory without end).
    fn append_line(&mut self, entry: bool, line: String) -> Result<(), String> {
        self.pending.push((entry, line));
        let over = self.pending.len().saturating_sub(self.cap * 2);
        self.pending.drain(..over);
        self.write_pending()
    }

    /// Try to write the waiting lines (also at shutdown: one last chance).
    pub fn write_pending(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut buf = String::new();
        if self.needs_newline {
            buf.push('\n');
        }
        for (_, l) in &self.pending {
            buf.push_str(l);
            buf.push('\n');
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| format!("history open: {e}"))?;
        if let Err(e) = f.write_all(buf.as_bytes()) {
            // Part of it may be on disk: the retry starts on a fresh line.
            self.needs_newline = true;
            return Err(format!("history write: {e}"));
        }
        self.pending.clear();
        self.needs_newline = false;
        Ok(())
    }

    /// Dictations that are in memory but not yet in the file.
    pub fn unsaved(&self) -> usize {
        self.pending.iter().filter(|(entry, _)| *entry).count()
    }

    /// Add one dictation. It stays in memory even when the disk write fails
    /// (see the top of the file).
    pub fn add(
        &mut self,
        run_id: u64,
        at_ms: u64,
        duration_ms: u64,
        language: Option<String>,
        raw: String,
        text: String,
    ) -> Result<(), String> {
        let entry = Entry {
            id: self.next_id,
            at_ms,
            duration_ms,
            language,
            raw,
            text,
            pasted: false,
        };
        self.next_id += 1;
        self.last_run = Some((run_id, entry.id));
        let line = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
        self.entries.push(entry);
        self.trim();
        self.append_line(true, line)
    }

    /// The paste of the newest dictation went through.
    pub fn mark_pasted(&mut self) -> Result<(), String> {
        let Some((_, id)) = self.last_run.take() else {
            return Ok(());
        };
        let Some(e) = self.entries.iter_mut().rev().find(|e| e.id == id) else {
            return Ok(());
        };
        e.pasted = true;
        self.append_line(false, format!("{{\"id\":{id},\"pasted\":true}}"))
    }

    /// Newest first. `query` is a case-insensitive substring of text or raw
    /// text. Returns (matches in total, the requested page).
    pub fn page(&self, query: &str, offset: usize, limit: usize) -> (usize, Vec<Entry>) {
        let q = query.trim().to_lowercase();
        let hit = |e: &&Entry| {
            q.is_empty() || e.text.to_lowercase().contains(&q) || e.raw.to_lowercase().contains(&q)
        };
        let total = self.entries.iter().filter(hit).count();
        let page = self
            .entries
            .iter()
            .rev()
            .filter(hit)
            .skip(offset)
            .take(limit)
            .cloned()
            .collect();
        (total, page)
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Oldest first, for export.
    pub fn all(&self) -> &[Entry] {
        &self.entries
    }

    /// Remove one entry and rewrite the file. Nothing changes on failure.
    pub fn delete(&mut self, id: u64) -> Result<bool, String> {
        let Some(pos) = self.entries.iter().position(|e| e.id == id) else {
            return Ok(false);
        };
        let mut rest = self.entries.clone();
        rest.remove(pos);
        rewrite(&self.path, &rest)?;
        self.entries = rest;
        self.needs_newline = false;
        self.pending.clear(); // the file now holds what memory holds
        Ok(true)
    }

    /// Remove everything; returns how many entries went.
    pub fn clear(&mut self) -> Result<usize, String> {
        rewrite(&self.path, &[])?;
        self.needs_newline = false;
        self.pending.clear();
        self.last_run = None;
        Ok(std::mem::take(&mut self.entries).len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tfl-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn add(s: &mut Store, run: u64, text: &str) {
        s.add(
            run,
            run * 1000,
            900,
            Some("de".into()),
            format!("raw {text}"),
            text.into(),
        )
        .unwrap();
    }

    #[test]
    fn missing_file_is_empty_and_survives_restart() {
        let d = dir("restart");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        assert_eq!(s.len(), 0);
        add(&mut s, 1, "eins");
        add(&mut s, 2, "zwei");
        s.mark_pasted().unwrap();
        drop(s);
        let s = Store::open(p, 10).unwrap();
        let (total, page) = s.page("", 0, 10);
        assert_eq!(total, 2);
        assert_eq!(page[0].text, "zwei"); // newest first
        assert!(page[0].pasted);
        assert!(!page[1].pasted);
        assert_eq!(page[1].language.as_deref(), Some("de"));
    }

    #[test]
    fn broken_lines_are_skipped_and_ids_keep_growing() {
        let d = dir("broken");
        let p = d.join(FILE);
        let good = |id: u64, t: &str| {
            format!("{{\"id\":{id},\"at_ms\":1,\"duration_ms\":2,\"language\":null,\"raw\":\"r\",\"text\":\"{t}\",\"pasted\":false}}\n")
        };
        let mut content = good(5, "a");
        content.push_str("this is not json\n");
        content.push_str("{\"id\":\"x\",\"text\":3}\n");
        content.push_str("{\"foo\":1}\n");
        content.push_str(&good(6, "b"));
        content.push_str("{\"id\":6,\"at_ms\":9,\"te"); // torn last line, no newline
        std::fs::write(&p, content).unwrap();
        let mut s = Store::open(p.clone(), 10).unwrap();
        assert_eq!(s.len(), 2);
        add(&mut s, 1, "c");
        drop(s);
        // the repair made the file clean: three good lines, nothing torn in front of the new one
        let s = Store::open(p.clone(), 10).unwrap();
        let ids: Vec<u64> = s.all().iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![5, 6, 7]);
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text.lines().count(), 3);
    }

    #[test]
    fn invalid_utf8_does_not_stop_loading() {
        let d = dir("utf8");
        let p = d.join(FILE);
        let mut bytes = b"{\"id\":1,\"text\":\"ok\"}\n".to_vec();
        bytes.extend_from_slice(&[0xff, 0xfe, b'\n']);
        bytes.extend_from_slice(b"{\"id\":2,\"text\":\"auch\"}\n");
        std::fs::write(&p, bytes).unwrap();
        assert_eq!(Store::open(p, 10).unwrap().len(), 2);
    }

    #[test]
    fn cap_drops_the_oldest_at_start_and_in_memory() {
        let d = dir("cap");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 3).unwrap();
        for i in 1..=5 {
            add(&mut s, i, &format!("t{i}"));
        }
        assert_eq!(s.len(), 3);
        assert_eq!(s.page("", 0, 10).1[2].text, "t3");
        // the file still holds all five until the next start
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 5);
        drop(s);
        let s = Store::open(p.clone(), 3).unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 3);
        // lowering the cap at run time trims memory
        let mut s = Store::open(p, 3).unwrap();
        s.set_cap(1);
        assert_eq!(s.page("", 0, 10).1[0].text, "t5");
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn search_ignores_case_and_handles_umlauts() {
        let d = dir("search");
        let mut s = Store::open(d.join(FILE), 10).unwrap();
        add(&mut s, 1, "Das Wetter ist schön");
        add(&mut s, 2, "ÄRGER im Büro");
        add(&mut s, 3, "nichts davon");
        assert_eq!(s.page("SCHÖN", 0, 10).0, 1);
        assert_eq!(s.page("ärger", 0, 10).1[0].text, "ÄRGER im Büro");
        assert_eq!(s.page("BÜRO", 0, 10).0, 1);
        assert_eq!(s.page("raw nichts", 0, 10).0, 1); // raw text is searched too
        assert_eq!(s.page("  ", 0, 10).0, 3);
        assert_eq!(s.page("gibtsnicht", 0, 10).0, 0);
    }

    #[test]
    fn pages_are_newest_first_and_counted() {
        let d = dir("pages");
        let mut s = Store::open(d.join(FILE), 100).unwrap();
        for i in 1..=7 {
            add(&mut s, i, &format!("t{i}"));
        }
        let (total, p1) = s.page("", 0, 3);
        assert_eq!(total, 7);
        let t: Vec<_> = p1.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["t7", "t6", "t5"]);
        let t: Vec<_> = s.page("", 6, 3).1.iter().map(|e| e.text.clone()).collect();
        assert_eq!(t, ["t1"]);
        assert!(s.page("", 20, 3).1.is_empty());
    }

    #[test]
    fn delete_removes_one_and_survives_restart() {
        let d = dir("delete");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        add(&mut s, 1, "a");
        add(&mut s, 2, "b");
        add(&mut s, 3, "c");
        let id = s.page("b", 0, 1).1[0].id;
        assert!(s.delete(id).unwrap());
        assert!(!s.delete(id).unwrap());
        assert_eq!(s.len(), 2);
        drop(s);
        let s = Store::open(p, 10).unwrap();
        assert_eq!(s.page("", 0, 10).1.len(), 2);
        assert_eq!(s.page("b", 0, 10).0, 0);
    }

    #[test]
    fn clear_empties_memory_and_file() {
        let d = dir("clear");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        add(&mut s, 1, "a");
        add(&mut s, 2, "b");
        assert_eq!(s.clear().unwrap(), 2);
        assert_eq!(s.len(), 0);
        assert_eq!(std::fs::read(&p).unwrap().len(), 0);
        s.mark_pasted().unwrap(); // nothing to mark, no error
        add(&mut s, 3, "c");
        assert_eq!(Store::open(p, 10).unwrap().len(), 1);
    }

    #[test]
    fn unreadable_file_is_an_error_not_a_wipe() {
        let d = dir("unreadable");
        // a directory where the file should be: read fails with something other than NotFound
        std::fs::create_dir_all(d.join(FILE)).unwrap();
        assert!(Store::open(d.join(FILE), 10).is_err());
    }

    #[test]
    fn lines_that_could_not_be_written_wait_and_follow_in_order() {
        let d = dir("pending");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        add(&mut s, 1, "eins");
        let kept = d.join("kept.jsonl");
        std::fs::rename(&p, &kept).unwrap();
        std::fs::create_dir(&p).unwrap(); // not writable now
        let fails = s.add(2, 2000, 900, None, "raw".into(), "zwei".into());
        assert!(fails.is_err());
        assert!(s
            .add(3, 3000, 900, None, "raw".into(), "drei".into())
            .is_err());
        assert!(s.mark_pasted().is_err());
        assert_eq!(
            (s.len(), s.unsaved()),
            (3, 2),
            "memory has all, disk lacks two"
        );
        std::fs::remove_dir(&p).unwrap();
        std::fs::rename(&kept, &p).unwrap();
        add(&mut s, 4, "vier");
        assert_eq!(s.unsaved(), 0);
        drop(s);
        let s = Store::open(p, 10).unwrap();
        let t: Vec<_> = s.all().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["eins", "zwei", "drei", "vier"]);
        assert!(s.all()[2].pasted, "the marker waited too");
    }

    #[test]
    fn delete_ends_the_wait_and_a_repeated_line_loads_once() {
        let d = dir("repeat");
        let p = d.join(FILE);
        let line = |id: u64| {
            format!("{{\"id\":{id},\"at_ms\":1,\"duration_ms\":2,\"language\":null,\"raw\":\"r\",\"text\":\"t{id}\",\"pasted\":false}}
")
        };
        // a write that went half through and was retried
        std::fs::write(&p, format!("{}{}{}{}", line(1), line(2), line(1), line(2))).unwrap();
        let mut s = Store::open(p.clone(), 10).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(
            std::fs::read_to_string(&p).unwrap().lines().count(),
            2,
            "tidied"
        );
        let kept = d.join("kept.jsonl");
        std::fs::rename(&p, &kept).unwrap();
        std::fs::create_dir(&p).unwrap();
        assert!(s.add(3, 3, 1, None, "r".into(), "drei".into()).is_err());
        std::fs::remove_dir(&p).unwrap();
        std::fs::rename(&kept, &p).unwrap();
        let id = s.page("t1", 0, 1).1[0].id;
        assert!(s.delete(id).unwrap());
        assert_eq!(s.unsaved(), 0, "the rewrite wrote the entry that waited");
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 2);
    }
}
