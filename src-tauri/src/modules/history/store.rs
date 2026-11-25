//! The history file: append-only, one dictation per line, encrypted at rest.
//!
//! A line is `dp1:` plus the base64 of the entry's JSON protected with Windows
//! DPAPI (current user): only this account on this PC reads it. One line each,
//! so appending, tearing and skipping work as before and a damaged line costs
//! one entry. A plain JSON line (files before 0.6) is read and the file is
//! rewritten encrypted at once (temp file, rename). Lines that do not decrypt
//! are kept: the whole file is copied to `history.jsonl.bad-<ms>` before the
//! rewrite that leaves them out. Export is plain text on purpose.
//!
//! Two kinds of entry: an entry (has `text`, the protocol of one dictation, also
//! of one that was not pasted) and, in files of the first format, a marker
//! `{"id":N,"pasted":true}` (read and folded in, never written any more).
//! Entries of the first format lack the newer fields and read as empty ones.
//! Loading skips any line that does not parse (a crash can tear the last one).
//! The file is rewritten (temp file, then rename) only when it is opened and
//! dirty, and on delete or clear: never on a timer, never per dictation.
//!
//! A line that cannot be appended (disk full, file locked) is not lost: the
//! entry stays in memory, where the user can see and copy it, and its line
//! waits in `pending`. The next append writes the waiting lines first; a
//! delete or clear rewrites the file and ends the wait. `unsaved()` tells the UI.

use crate::core::errors::io_message;
use crate::core::platform;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const FILE: &str = "history.jsonl";
const PREFIX: &str = "dp1:";
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64(d: &[u8]) -> String {
    let mut s = String::with_capacity(d.len() / 3 * 4 + 4);
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() {
                B64[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    s
}

fn unb64(s: &str) -> Option<Vec<u8>> {
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0);
    for b in s.trim_end_matches('=').bytes() {
        acc = acc << 6 | B64.iter().position(|&c| c == b)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// One file line for `json`. Never falls back to plain text.
fn seal(json: &str) -> Result<String, String> {
    Ok(format!(
        "{PREFIX}{}",
        b64(&platform::protect(json.as_bytes())?)
    ))
}

fn unseal(line: &str) -> Option<String> {
    let blob = unb64(line.strip_prefix(PREFIX)?)?;
    String::from_utf8(platform::unprotect(&blob).ok()?).ok()
}
pub const DEFAULT_CAP: usize = 2000;

/// What one text stage did (a `StageTrace` of the protocol).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub module: String,
    /// `changed`, `unchanged`, `rejected`, `failed`, `timeout`, `skipped`.
    pub outcome: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub model: Option<String>,
    /// What the stage ran with (the refinement preset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// For `rejected`: the proposal that was discarded. Lives in this file and
    /// the window only; never in the log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Unique and growing across runs (the pipeline's own id restarts at 1).
    pub id: u64,
    #[serde(default)]
    pub at_ms: u64,
    /// Key held (or toggle on): the length of the take.
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub language: Option<String>,
    /// Whisper's text.
    #[serde(default)]
    pub raw: String,
    /// After the rule-based cleanup.
    #[serde(default)]
    pub cleaned: Option<String>,
    /// The final text: what was pasted, or would have been.
    pub text: String,
    #[serde(default)]
    pub stages: Vec<Stage>,
    #[serde(default)]
    pub transcribe_ms: Option<u64>,
    #[serde(default)]
    pub refine_ms: Option<u64>,
    #[serde(default)]
    pub whisper_model: Option<String>,
    /// Engine restarts this take needed.
    #[serde(default)]
    pub engine_restarts: u32,
    /// `pasted`, `cancelled`, `dropped`, `failed`; empty in the first format.
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub pasted: bool,
}

/// How an entry looks as a chip: the tone (`ok`, `plain`, `alert`; red only when
/// nothing was pasted), a short label that fits a chip, and the reason in full.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub tone: &'static str,
    pub label: String,
    pub why: Option<String>,
}

impl Status {
    fn new(tone: &'static str, label: impl Into<String>, why: Option<String>) -> Status {
        Status {
            tone,
            label: label.into(),
            why: why.filter(|w| !w.is_empty()),
        }
    }

    /// "Refine rejected: translation suspected": label and reason in one line.
    pub fn full(&self) -> String {
        match &self.why {
            Some(w) => format!("{}: {w}", self.label),
            None => self.label.clone(),
        }
    }
}

impl Entry {
    /// One status for the list and the export. Refinement decides for a pasted
    /// dictation (a refinement that did not deliver still pasted the raw text:
    /// "Raw pasted", not an alarm); for one that was not pasted, the reason
    /// does. The short reasons of the pipeline (cancelled, too short, ...) stay
    /// in the label; free text (a guard, a failure) goes to `why`.
    pub fn status(&self) -> Status {
        let plain = |s: &str| s.split_once(": ").map_or(s, |(_, m)| m).replace('_', " ");
        let reason = self.reason.as_deref().map(plain);
        match self.outcome.as_str() {
            "" if self.pasted => Status::new("plain", "Pasted", None),
            "" => Status::new("plain", "Not pasted", None),
            "cancelled" => Status::new("plain", "Not pasted: cancelled", None),
            "dropped" => Status::new(
                "plain",
                format!("Not pasted: {}", reason.unwrap_or_default()),
                None,
            ),
            "failed" => Status::new("alert", "Not pasted", reason),
            _ => {
                let Some(st) = self.stages.iter().find(|s| s.module == "refinement") else {
                    return Status::new("plain", "Raw only", None);
                };
                let why = |what: &str| {
                    let r = st.reason.as_deref().map(|r| r.replace('_', " "));
                    Some(r.map_or(what.to_string(), |r| format!("{what} ({r})")))
                };
                match st.outcome.as_str() {
                    "changed" => Status::new("ok", "Refined", None),
                    "unchanged" => Status::new("plain", "Refined, no change", None),
                    "rejected" => Status::new("plain", "Raw pasted", why("refinement rejected")),
                    "failed" => Status::new("plain", "Raw pasted", why("refinement failed")),
                    "timeout" => {
                        Status::new("plain", "Raw pasted", Some("refinement timed out".into()))
                    }
                    _ => Status::new("plain", "Raw only", None),
                }
            }
        }
    }
}

pub struct Store {
    path: PathBuf,
    /// Oldest first.
    entries: Vec<Entry>,
    cap: usize,
    next_id: u64,
    /// The file lacks a final newline and could not be repaired yet.
    needs_newline: bool,
    /// Lines the disk has not taken yet: (is an entry, the line), oldest first.
    pending: Vec<(bool, String)>,
}

/// What loading found.
struct Loaded {
    entries: Vec<Entry>,
    /// Plain lines (to encrypt), marker lines, unparsable lines or a missing final newline.
    dirty: bool,
    ends_clean: bool,
    /// Encrypted lines that did not decrypt (a torn last line does not count).
    undecryptable: usize,
}

fn parse(bytes: &[u8]) -> Loaded {
    let text = String::from_utf8_lossy(bytes);
    let mut entries: Vec<Entry> = Vec::new();
    let mut dirty = false;
    let mut undecryptable = 0;
    let ends_clean = bytes.is_empty() || bytes.ends_with(b"\n");
    let count = text.split('\n').count();
    for (i, line) in text.split('\n').enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let json = if line.starts_with(PREFIX) {
            match unseal(line) {
                Some(j) => j,
                None => {
                    dirty = true;
                    undecryptable += usize::from(ends_clean || i + 1 < count);
                    continue;
                }
            }
        } else {
            dirty = true; // plain text: encrypted by the next rewrite
            line.to_string()
        };
        let Ok(v) = serde_json::from_str::<Value>(&json) else {
            dirty = true;
            continue;
        };
        if v.get("text").is_some() {
            match serde_json::from_value::<Entry>(v) {
                Ok(e) => entries.push(e),
                Err(_) => dirty = true,
            }
            continue;
        }
        dirty = true; // a marker of the first format: folded into its entry on the next rewrite
        if let (Some(id), Some(p)) = (
            v.get("id").and_then(Value::as_u64),
            v.get("pasted").and_then(Value::as_bool),
        ) {
            if let Some(e) = entries.iter_mut().rev().find(|e| e.id == id) {
                e.pasted = p;
            }
        }
    }
    // A retry after a write that went half through can repeat a line: keep the last.
    let (before, mut seen) = (entries.len(), std::collections::HashSet::new());
    entries.reverse();
    entries.retain(|e| seen.insert(e.id));
    entries.reverse();
    dirty |= entries.len() != before;
    Loaded {
        entries,
        dirty,
        ends_clean,
        undecryptable,
    }
}

fn lines(entries: &[Entry]) -> Result<String, String> {
    let mut s = String::new();
    for e in entries {
        s.push_str(&seal(
            &serde_json::to_string(e).map_err(|e| e.to_string())?,
        )?);
        s.push('\n');
    }
    Ok(s)
}

/// Copy the file aside before a rewrite drops lines that did not decrypt.
fn keep_aside(path: &Path) -> bool {
    let to = path.with_extension(format!("jsonl.bad-{}", crate::core::unix_ms()));
    match std::fs::copy(path, &to) {
        Ok(_) => {
            log::warn!(
                "history: lines did not decrypt; the file is kept as {}",
                to.display()
            );
            true
        }
        Err(e) => {
            log::warn!("history: cannot keep the file aside ({e}); it stays as it is");
            false
        }
    }
}

/// Replace the file with `entries`: write a temp file, then rename over it.
fn rewrite(path: &Path, entries: &[Entry]) -> Result<(), String> {
    let tmp = path.with_extension("jsonl.tmp");
    std::fs::write(&tmp, lines(entries)?).map_err(|e| io_message("history write", &e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io_message("history replace", &e)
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
            Err(e) => return Err(io_message("history read", &e)),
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
            pending: Vec::new(),
        };
        let kept = loaded.undecryptable == 0 || keep_aside(&store.path);
        if kept && (loaded.dirty || over > 0 || !loaded.ends_clean) {
            match rewrite(&store.path, &store.entries) {
                Ok(()) => store.needs_newline = false,
                Err(e) => log::warn!("history: {e}; file stays as it is"),
            }
        }
        Ok(store)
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
            .map_err(|e| io_message("history open", &e))?;
        if let Err(e) = f.write_all(buf.as_bytes()) {
            // Part of it may be on disk: the retry starts on a fresh line.
            self.needs_newline = true;
            return Err(io_message("history write", &e));
        }
        self.pending.clear();
        self.needs_newline = false;
        Ok(())
    }

    /// Dictations that are in memory but not yet in the file.
    pub fn unsaved(&self) -> usize {
        self.pending.iter().filter(|(entry, _)| *entry).count()
    }

    /// Add one dictation (its `id` is set here). It stays in memory even when
    /// the disk write fails (see the top of the file).
    pub fn add(&mut self, mut entry: Entry) -> Result<(), String> {
        entry.id = self.next_id;
        entry.pasted = entry.outcome == "pasted";
        self.next_id += 1;
        let json = serde_json::to_string(&entry).map_err(|e| e.to_string());
        self.entries.push(entry);
        self.trim();
        self.append_line(true, seal(&json?)?)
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
        Ok(std::mem::take(&mut self.entries).len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Store {
        fn len(&self) -> usize {
            self.entries.len()
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tfl-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn entry(run: u64, text: &str, outcome: &str) -> Entry {
        Entry {
            at_ms: run * 1000,
            duration_ms: 900,
            language: Some("de".into()),
            raw: format!("raw {text}"),
            text: text.into(),
            outcome: outcome.into(),
            ..Entry::default()
        }
    }

    fn add(s: &mut Store, run: u64, text: &str) {
        s.add(entry(run, text, "pasted")).unwrap();
    }

    fn stage(module: &str, outcome: &str, reason: Option<&str>) -> Stage {
        Stage {
            module: module.into(),
            outcome: outcome.into(),
            reason: reason.map(Into::into),
            ms: 400,
            model: None,
            detail: None,
            output: None,
        }
    }

    #[test]
    fn missing_file_is_empty_and_survives_restart() {
        let d = dir("restart");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        assert_eq!(s.len(), 0);
        add(&mut s, 1, "eins");
        s.add(entry(2, "zwei", "cancelled")).unwrap();
        drop(s);
        let s = Store::open(p, 10).unwrap();
        let (total, page) = s.page("", 0, 10);
        assert_eq!(total, 2);
        assert_eq!(page[0].text, "zwei"); // newest first
        assert!(!page[0].pasted);
        assert_eq!(page[0].outcome, "cancelled");
        assert!(page[1].pasted);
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
        assert!(s.add(entry(2, "zwei", "pasted")).is_err());
        assert!(s.add(entry(3, "drei", "dropped")).is_err());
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
        assert_eq!(s.all()[2].outcome, "dropped");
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
        assert!(s.add(entry(3, "drei", "pasted")).is_err());
        std::fs::remove_dir(&p).unwrap();
        std::fs::rename(&kept, &p).unwrap();
        let id = s.page("t1", 0, 1).1[0].id;
        assert!(s.delete(id).unwrap());
        assert_eq!(s.unsaved(), 0, "the rewrite wrote the entry that waited");
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 2);
    }

    #[test]
    fn the_first_format_still_reads_and_a_marker_folds_in() {
        let d = dir("legacy");
        let p = d.join(FILE);
        let old = |id: u64, t: &str| {
            format!("{{\"id\":{id},\"at_ms\":5,\"duration_ms\":2,\"language\":\"de\",\"raw\":\"roh\",\"text\":\"{t}\",\"pasted\":false}}
")
        };
        let content = format!(
            "{}{}{{\"id\":1,\"pasted\":true}}
",
            old(1, "eins"),
            old(2, "zwei")
        );
        std::fs::write(&p, content).unwrap();
        let mut s = Store::open(p.clone(), 10).unwrap();
        let all = s.all().to_vec();
        assert_eq!((all.len(), all[0].pasted, all[1].pasted), (2, true, false));
        assert_eq!(all[0].outcome, "");
        assert!(all[0].stages.is_empty() && all[0].cleaned.is_none());
        assert_eq!(all[0].status().full(), "Pasted");
        assert_eq!(all[1].status().full(), "Not pasted");
        assert!(all[0].stages.is_empty() && all[0].engine_restarts == 0);
        // new entries follow the old ones
        add(&mut s, 3, "drei");
        drop(s);
        let s = Store::open(p, 10).unwrap();
        assert_eq!(s.all().iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn a_new_entry_keeps_every_field_through_the_file() {
        let d = dir("fields");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        let mut e = entry(1, "Hallo Welt.", "pasted");
        e.cleaned = Some("Hallo äh Welt.".into());
        e.stages = vec![Stage {
            model: Some("qwen.gguf".into()),
            detail: Some("Summary (rewrite)".into()),
            output: Some("Eine Zusammenfassung.".into()),
            ..stage("refinement", "rejected", Some("translation suspected"))
        }];
        e.engine_restarts = 1;
        e.transcribe_ms = Some(310);
        e.refine_ms = Some(400);
        e.whisper_model = Some("ggml-large-v3-turbo.bin".into());
        s.add(e.clone()).unwrap();
        drop(s);
        let got = Store::open(p, 10).unwrap().all()[0].clone();
        e.id = got.id;
        e.pasted = true;
        assert_eq!(got, e);
    }

    fn asides(d: &Path) -> Vec<PathBuf> {
        let rd = std::fs::read_dir(d).unwrap().flatten();
        rd.map(|e| e.path())
            .filter(|p| p.to_string_lossy().contains(".bad-"))
            .collect()
    }

    #[test]
    fn base64_round_trips_every_length() {
        for n in 0..40u8 {
            let data: Vec<u8> = (0..n)
                .map(|i| i.wrapping_mul(37).wrapping_add(250))
                .collect();
            assert_eq!(unb64(&b64(&data)).unwrap(), data);
        }
        assert_eq!(b64(b"Man"), "TWFu");
        assert_eq!(b64(b"Ma"), "TWE=");
        assert!(unb64("T*Fu").is_none());
    }

    #[test]
    fn the_file_holds_no_plain_text_and_round_trips() {
        let d = dir("crypt");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        add(&mut s, 1, "Geheimer Satz eins");
        add(&mut s, 2, "Zwei äöü");
        drop(s);
        let bytes = std::fs::read(&p).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("Geheim") && !text.contains("raw") && !text.contains('{'));
        assert!(text.lines().all(|l| l.starts_with(PREFIX)));
        assert_eq!(text.lines().count(), 2);
        let s = Store::open(p, 10).unwrap();
        let t: Vec<_> = s.all().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["Geheimer Satz eins", "Zwei äöü"]);
        assert!(asides(&d).is_empty());
    }

    #[test]
    fn a_plain_file_is_read_once_and_rewritten_encrypted() {
        let d = dir("migrate");
        let p = d.join(FILE);
        let plain = |id: u64, t: &str| {
            format!("{{\"id\":{id},\"at_ms\":5,\"text\":\"{t}\",\"raw\":\"r\",\"outcome\":\"pasted\"}}\n")
        };
        std::fs::write(
            &p,
            format!("{}{}", plain(1, "alt eins"), plain(2, "alt zwei")),
        )
        .unwrap();
        let mut s = Store::open(p.clone(), 10).unwrap();
        assert_eq!(s.len(), 2);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("alt") && text.lines().all(|l| l.starts_with(PREFIX)));
        assert!(!p.with_extension("jsonl.tmp").exists());
        assert!(asides(&d).is_empty(), "nothing failed, nothing to keep");
        add(&mut s, 3, "neu");
        drop(s);
        let s = Store::open(p, 10).unwrap();
        assert_eq!(s.all().iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(s.all()[0].text, "alt eins");
    }

    #[test]
    fn a_line_that_does_not_decrypt_is_kept_aside_not_deleted() {
        let d = dir("badline");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        for i in 1..=3 {
            add(&mut s, i, &format!("t{i}"));
        }
        drop(s);
        let original = std::fs::read_to_string(&p).unwrap();
        let mut lines: Vec<String> = original.lines().map(String::from).collect();
        lines[1] = format!("{PREFIX}{}", b64(b"not a dpapi blob"));
        lines.push("dp1:@@@".into());
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        let damaged = std::fs::read_to_string(&p).unwrap();
        let s = Store::open(p.clone(), 10).unwrap();
        let t: Vec<_> = s.all().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["t1", "t3"]);
        let kept = asides(&d);
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), damaged);
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 2);
        drop(s);
        // clean now: the next start makes no second copy
        Store::open(p, 10).unwrap();
        assert_eq!(asides(&d).len(), 1);
    }

    #[test]
    fn a_torn_last_line_is_not_a_failed_decryption() {
        let d = dir("torn");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        add(&mut s, 1, "eins");
        add(&mut s, 2, "zwei");
        drop(s);
        let mut text = std::fs::read_to_string(&p).unwrap();
        text.truncate(text.len() - 20); // a crash in the middle of the last line
        std::fs::write(&p, text).unwrap();
        let s = Store::open(p, 10).unwrap();
        assert_eq!(s.len(), 1);
        assert!(asides(&d).is_empty());
    }

    #[test]
    fn a_deleted_entry_is_gone_from_the_encrypted_file() {
        let d = dir("deleteenc");
        let p = d.join(FILE);
        let mut s = Store::open(p.clone(), 10).unwrap();
        add(&mut s, 1, "bleibt");
        add(&mut s, 2, "geht");
        let before = std::fs::read_to_string(&p).unwrap();
        let id = s.page("geht", 0, 1).1[0].id;
        assert!(s.delete(id).unwrap());
        let after = std::fs::read_to_string(&p).unwrap();
        assert_eq!(after.lines().count(), 1);
        assert!(after.lines().all(|l| l.starts_with(PREFIX)));
        assert!(
            before.lines().any(|l| !after.contains(l)),
            "the line of the entry is gone"
        );
        drop(s);
        let s = Store::open(p, 10).unwrap();
        assert_eq!(s.page("geht", 0, 10).0, 0);
        assert_eq!(s.page("bleibt", 0, 10).0, 1);
    }

    #[test]
    fn the_status_names_what_happened() {
        let with = |outcome: &str, reason: Option<&str>, stages: Vec<Stage>| Entry {
            outcome: outcome.into(),
            reason: reason.map(Into::into),
            stages,
            ..Entry::default()
        };
        // (tone, chip label, reason in full)
        let st = |e: Entry| {
            let s = e.status();
            (s.tone, s.label, s.why.unwrap_or_default())
        };
        let s = |t: &'static str, l: &str, w: &str| (t, l.to_string(), w.to_string());
        let r = |o: &str, why: Option<&str>| {
            vec![stage("vocab", "changed", None), stage("refinement", o, why)]
        };
        assert_eq!(st(with("pasted", None, vec![])), s("plain", "Raw only", ""));
        assert_eq!(
            st(with("pasted", None, r("changed", None))),
            s("ok", "Refined", "")
        );
        assert_eq!(
            st(with("pasted", None, r("unchanged", None))),
            s("plain", "Refined, no change", "")
        );
        // the chip stays short, the reason is kept in full
        let long = Some("translation suspected: too many English words");
        assert_eq!(
            st(with("pasted", None, r("rejected", long))),
            s(
                "plain",
                "Raw pasted",
                "refinement rejected (translation suspected: too many English words)"
            )
        );
        assert_eq!(
            with("pasted", None, r("rejected", long)).status().full(),
            "Raw pasted: refinement rejected (translation suspected: too many English words)"
        );
        assert_eq!(
            st(with("pasted", None, r("failed", Some("x")))),
            s("plain", "Raw pasted", "refinement failed (x)")
        );
        assert_eq!(
            st(with("pasted", None, r("timeout", None))),
            s("plain", "Raw pasted", "refinement timed out")
        );
        assert_eq!(
            st(with("pasted", None, r("skipped", Some("too short")))),
            s("plain", "Raw only", "")
        );
        // only a vocabulary stage ran: still raw
        let only_vocab = vec![stage("vocab", "changed", None)];
        assert_eq!(
            st(with("pasted", None, only_vocab)),
            s("plain", "Raw only", "")
        );
        assert_eq!(
            st(with("cancelled", None, vec![])),
            s("plain", "Not pasted: cancelled", "")
        );
        assert_eq!(
            st(with("dropped", Some("hallucination"), vec![])),
            s("plain", "Not pasted: hallucination", "")
        );
        assert_eq!(
            st(with("dropped", Some("too_short"), vec![])),
            s("plain", "Not pasted: too short", "")
        );
        let failed = with(
            "failed",
            Some("paste: connection refused by the target"),
            vec![],
        );
        assert_eq!(
            st(failed.clone()),
            s("alert", "Not pasted", "connection refused by the target")
        );
        assert_eq!(
            failed.status().full(),
            "Not pasted: connection refused by the target"
        );
    }
}
