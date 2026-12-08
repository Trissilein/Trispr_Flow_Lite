//! The history files: append-only, one dictation per line, encrypted at rest,
//! one file per month (`history/2026-11.jsonl`, month of the entry's time in UTC).
//!
//! A line is `dp1:` plus the base64 of the entry's JSON protected with Windows
//! DPAPI (current user): only this account on this PC reads it. One line each,
//! so appending, tearing and skipping work as before and a damaged line costs
//! one entry. A plain JSON line (files before 0.6) is read and its file is
//! rewritten encrypted at once (temp file, rename). Lines that do not decrypt
//! are kept: the whole file is copied to `<file>.bad-<ms>` before the rewrite
//! that leaves them out. Export is plain text on purpose.
//!
//! The single `history.jsonl` of versions of older versions is split into month files
//! at the first start and removed once all of them are written (see `open`).
//! Months make cleanup easy: delete one entry or one month and only that file
//! is rewritten or removed.
//!
//! Two kinds of entry: an entry (has `text`, the protocol of one dictation, also
//! of one that was not pasted) and, in files of the first format, a marker
//! `{"id":N,"pasted":true}` (read and folded in, never written any more).
//! Entries of the first format lack the newer fields and read as empty ones.
//! Loading skips any line that does not parse (a crash can tear the last one).
//! A file is rewritten (temp file, then rename) only when it is opened and
//! dirty, and on delete or clear: never on a timer, never per dictation.
//!
//! A line that cannot be appended (disk full, file locked) is not lost: the
//! entry stays in memory, where the user can see and copy it, and its line
//! waits in `pending`. The next append writes the waiting lines first; a
//! delete or clear rewrites the file and ends the wait. `unsaved()` tells the UI.

use crate::core::errors::io_message;
use crate::core::platform;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// The folder (under the data folder) with the month files.
pub const DIR: &str = "history";
/// The one file of versions of older versions: split into month files at the first start.
pub const LEGACY: &str = "history.jsonl";
const PREFIX: &str = "dp1:";
fn b64(d: &[u8]) -> String {
    STANDARD.encode(d)
}

fn unb64(s: &str) -> Option<Vec<u8>> {
    STANDARD.decode(s).ok()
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
/// Lines that wait for a disk that does not answer: a disk that is gone for good
/// must not grow memory without end.
const PENDING_MAX: usize = 10_000;

/// What one text stage did (a `StageTrace` of the protocol).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub module: String,
    /// `changed`, `unchanged`, `rejected`, `failed`, `timeout`, `skipped`.
    pub outcome: String,
    pub reason: Option<String>,
    #[serde(default)]
    pub ms: u64,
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
    pub language: Option<String>,
    /// Whisper's text.
    #[serde(default)]
    pub raw: String,
    /// After the rule-based cleanup.
    pub cleaned: Option<String>,
    /// The final text: what was pasted, or would have been.
    pub text: String,
    #[serde(default)]
    pub stages: Vec<Stage>,
    pub transcribe_ms: Option<u64>,
    pub refine_ms: Option<u64>,
    pub whisper_model: Option<String>,
    /// Engine restarts this take needed.
    #[serde(default)]
    pub engine_restarts: u32,
    /// `pasted`, `cancelled`, `dropped`, `failed`; empty in the first format.
    #[serde(default)]
    pub outcome: String,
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
            // No text field had the focus: the text waits for the paste hotkey or the next field.
            "held" => Status::new("plain", "Held", Some("no text field had focus".into())),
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
    /// The folder with one file per month.
    dir: PathBuf,
    /// Oldest first.
    entries: Vec<Entry>,
    next_id: u64,
    /// Older months not read yet, oldest first (see `load_next`).
    backlog: Vec<String>,
    /// Lines the disk has not taken yet: (month, line), oldest first. Each is an entry.
    pending: Vec<(String, String)>,
}

/// What `Store::import` found (and, when it wrote, did).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Imported {
    pub added: usize,
    pub duplicates: usize,
    /// Older than the retention: the next start would delete them.
    pub expired: usize,
}

/// What loading found.
struct Loaded {
    entries: Vec<Entry>,
    /// Plain lines (to encrypt), marker lines, unparsable lines or repeated entries.
    dirty: bool,
    /// Encrypted lines that did not decrypt (a torn last line does not count).
    undecryptable: usize,
}

/// A retry after a write that went half through can repeat a line: keep the last.
fn dedupe(entries: &mut Vec<Entry>) {
    let mut seen = HashSet::new();
    entries.reverse();
    entries.retain(|e| seen.insert(e.id));
    entries.reverse();
}

/// `unseal` of every line, on up to 8 threads when there are many: a year of
/// dictations is some 40,000 lines and DPAPI takes about 0.2 ms for each.
fn unseal_all(lines: &[&str]) -> Vec<Option<String>> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    if lines.len() < 256 || threads < 2 {
        return lines.iter().map(|l| unseal(l)).collect();
    }
    std::thread::scope(|sc| {
        let work: Vec<_> = lines
            .chunks(lines.len().div_ceil(threads))
            .map(|c| sc.spawn(move || c.iter().map(|l| unseal(l)).collect::<Vec<_>>()))
            .collect();
        work.into_iter()
            .flat_map(|w| w.join().unwrap_or_default())
            .collect()
    })
}

fn parse(bytes: &[u8]) -> Loaded {
    let text = String::from_utf8_lossy(bytes);
    let mut entries: Vec<Entry> = Vec::new();
    let mut dirty = false;
    let mut undecryptable = 0;
    let ends_clean = bytes.is_empty() || bytes.ends_with(b"\n");
    let all: Vec<&str> = text.split('\n').map(str::trim).collect();
    for (i, (line, unsealed)) in all.iter().zip(unseal_all(&all)).enumerate() {
        if line.is_empty() {
            continue;
        }
        // `unsealed` is `Some` only for an encrypted line that decrypted.
        let json = match unsealed {
            Some(j) => j,
            None if line.starts_with(PREFIX) => {
                dirty = true;
                undecryptable += usize::from(ends_clean || i + 1 < all.len());
                continue;
            }
            None => {
                dirty = true; // plain text: encrypted by the next rewrite
                line.to_string()
            }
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
    let before = entries.len();
    dedupe(&mut entries);
    dirty |= entries.len() != before;
    Loaded {
        entries,
        dirty,
        undecryptable,
    }
}

fn lines(entries: &[&Entry]) -> Result<String, String> {
    let mut s = String::new();
    for e in entries {
        let json = serde_json::to_string(e).map_err(|e| e.to_string())?;
        s.push_str(&seal(&json)?);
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

/// `YYYY-MM` (UTC) of a Unix time in ms: the month file an entry lives in.
/// An entry without a time (the first format) lands in 1970-01.
pub fn month_of(at_ms: u64) -> String {
    let s = super::export::file_stamp(at_ms, 0);
    format!("{}-{}", &s[..4], &s[4..6])
}

fn is_month(m: &str) -> bool {
    let b = m.as_bytes();
    b.len() == 7
        && b[4] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || c.is_ascii_digit())
        && (1..=12).contains(&m[5..7].parse::<u32>().unwrap_or(0))
}

/// Months since year 0 of a `YYYY-MM` name: months compare and subtract as numbers.
fn month_index(m: &str) -> i64 {
    let n = |r: std::ops::Range<usize>| m.get(r).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0);
    n(0..4) * 12 + n(5..7)
}

/// The first month index that is kept: this month and the `keep_months` before
/// it, so a month stays until it is more than `keep_months` full months old.
/// `None` (0): keep forever.
/// Entries without a time (first format) sit in 1970-01; they are never "old".
fn is_old(month: &str, cut: i64) -> bool {
    month != "1970-01" && month_index(month) < cut
}

fn cutoff(keep_months: u32, now_ms: u64) -> Option<i64> {
    (keep_months > 0).then(|| month_index(&month_of(now_ms)) - i64::from(keep_months))
}

const MONTH_NAMES: &str =
    "January February March April May June July August September October November December";

/// `history-2026-11-November.jsonl`: says what it is, sorts by date.
pub fn month_file(dir: &Path, month: &str) -> PathBuf {
    let name = MONTH_NAMES
        .split(' ')
        .nth((month_index(month) - 1).rem_euclid(12) as usize);
    let name = name.unwrap_or_default();
    dir.join(format!("history-{month}-{name}.jsonl"))
}

/// The month files in `dir` as (month, path), oldest month first, under the
/// name of today and under the first one (`2026-11.jsonl`).
fn month_files(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_message("history folder", &e)),
    };
    let mut found = Vec::new();
    for f in rd.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".jsonl") else {
            continue;
        };
        let new = stem
            .strip_prefix("history-")
            .and_then(|r| r.get(..7))
            .filter(|m| is_month(m) && month_file(dir, m) == f.path());
        if let Some(m) = new.or(is_month(stem).then_some(stem)) {
            found.push((m.to_string(), f.path()));
        }
    }
    found.sort();
    Ok(found)
}

/// The months that have a file, oldest first.
fn month_names(dir: &Path) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = month_files(dir)?.into_iter().map(|f| f.0).collect();
    names.dedup();
    Ok(names)
}

fn read_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_message("history read", &e)),
    }
}

/// Make a month's file hold exactly `entries` (none: remove it). A temp file is
/// written first, then renamed over the file: a failure leaves the old file.
fn put(dir: &Path, month: &str, entries: &[&Entry]) -> Result<(), String> {
    let path = month_file(dir, month);
    if entries.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(io_message("history remove", &e)),
            _ => Ok(()),
        };
    }
    let tmp = path.with_extension("jsonl.tmp");
    std::fs::write(&tmp, lines(entries)?).map_err(|e| io_message("history write", &e))?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io_message("history replace", &e)
    })
}

/// Remove what else holds a month: the file under the first name
/// (`2026-11.jsonl`), the `.bad-*` copies and a `.tmp` of a failed rewrite.
fn remove_leftovers(dir: &Path, month: &str) {
    let new = month_file(dir, month);
    let names = [
        new.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        format!("{month}.jsonl"),
    ];
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let rest = names.iter().find_map(|n| name.strip_prefix(n.as_str()));
        if rest.is_some_and(|r| r.is_empty() || r == ".tmp" || r.starts_with(".bad-")) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Add `buf` to a month file. A last line that lacks its newline (a write that
/// went half through) gets one first, so the new lines start clean.
fn append(path: &Path, buf: &str) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)
        .map_err(|e| io_message("history open", &e))?;
    let mut last = *b"\n";
    if f.metadata().map_or(0, |m| m.len()) > 0 {
        f.seek(SeekFrom::End(-1))
            .and_then(|_| f.read_exact(&mut last))
            .map_err(|e| io_message("history read", &e))?;
    }
    let fresh = if last[0] == b'\n' { "" } else { "\n" };
    f.write_all(format!("{fresh}{buf}").as_bytes())
        .map_err(|e| io_message("history write", &e))
}

fn remove_logged(path: &Path) {
    if let Err(e) = std::fs::remove_file(path) {
        log::warn!("history: cannot remove {} ({e})", path.display());
    }
}

/// What one month's file (or files: new and old name) held.
struct MonthLoad {
    entries: Vec<Entry>,
    /// The month needs a rewrite (plain or damaged lines, a name that was merged).
    redo: bool,
    /// Old-name files to remove once the month is rewritten under the new name.
    stale: Vec<PathBuf>,
}

/// Read a month. A file with the old name `2026-11.jsonl` is renamed (no rewrite)
/// unless the new name exists as well: then both are merged by id.
fn read_month(dir: &Path, month: &str) -> Result<MonthLoad, String> {
    let (new, old) = (month_file(dir, month), dir.join(format!("{month}.jsonl")));
    let mut out = MonthLoad {
        entries: Vec::new(),
        redo: false,
        stale: Vec::new(),
    };
    for path in [&new, &old] {
        let Some(bytes) = read_file(path)? else {
            continue;
        };
        let l = parse(&bytes);
        out.entries.extend(l.entries);
        if l.dirty && (l.undecryptable == 0 || keep_aside(path)) {
            out.redo = true;
        }
        if path == &old && (new.exists() || std::fs::rename(&old, &new).is_err()) {
            out.redo = true;
            out.stale.push(old.clone());
        }
    }
    dedupe(&mut out.entries);
    Ok(out)
}

impl Store {
    /// Open the month files under `dir` (missing is fine). Months older than
    /// `keep_months` (see `cutoff`) are removed without being read. The newest
    /// month is read now, the older ones one by one with `load_next` (a year
    /// is some 40,000 lines and DPAPI decrypts about 0.2 ms each: reading them
    /// all would hold the start for seconds). Files that need it are tidied
    /// (plain lines encrypted, damaged lines kept in a `.bad` copy). A file that
    /// cannot be read is an error: rewriting it would destroy what is there.
    ///
    /// A `legacy` single file (of older versions) is split into month files by
    /// the time of each entry, all months read at once, and removed only after
    /// all of them are written; on any failure it stays as it is and the next
    /// start tries again (entries already written are found and merged by id).
    pub fn open(
        dir: PathBuf,
        legacy: &Path,
        keep_months: u32,
        now_ms: u64,
    ) -> Result<Store, String> {
        std::fs::create_dir_all(&dir).map_err(|e| io_message("history folder", &e))?;
        let cut = cutoff(keep_months, now_ms);
        let mut months = Vec::new();
        for (m, path) in month_files(&dir)? {
            if cut.is_some_and(|c| is_old(&m, c)) {
                remove_logged(&path);
            } else if months.last() != Some(&m) {
                months.push(m);
            }
        }
        let (mut entries, mut redo, mut stale) = (Vec::new(), BTreeSet::new(), Vec::new());
        let mut migrating = false;
        if let Some(bytes) = read_file(legacy)? {
            let l = parse(&bytes);
            if l.undecryptable > 0 && !keep_aside(legacy) {
                return Err("history: the old file has lines that do not decrypt and could not be copied aside; it stays as it is".into());
            }
            redo.extend(l.entries.iter().map(|e| month_of(e.at_ms)));
            (entries, migrating) = (l.entries, true);
        }
        let mut backlog = months.clone();
        let now_read = if migrating { backlog.len() } else { 1 };
        let read: Vec<String> = backlog.split_off(backlog.len().saturating_sub(now_read));
        for m in &read {
            let l = read_month(&dir, m)?;
            entries.extend(l.entries);
            if l.redo {
                redo.insert(m.clone());
            }
            stale.extend(l.stale.into_iter().map(|p| (m.clone(), p)));
        }
        dedupe(&mut entries);
        entries.sort_by_cached_key(|e| month_of(e.at_ms)); // stable: the order inside a month stays
        if let Some(c) = cut {
            let old = |e: &Entry| is_old(&month_of(e.at_ms), c);
            redo.extend(entries.iter().filter(|e| old(e)).map(|e| month_of(e.at_ms)));
            entries.retain(|e| !old(e));
        }
        let next_id = entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        let store = Store {
            dir,
            entries,
            next_id,
            backlog,
            pending: Vec::new(),
        };
        let mut failed = BTreeSet::new();
        for m in &redo {
            match put(&store.dir, m, &store.month_entries(m)) {
                Err(e) if migrating => return Err(e),
                Err(e) => {
                    log::warn!("history: {e}; file stays as it is");
                    failed.insert(m.clone());
                }
                Ok(()) => {}
            }
        }
        for (_, path) in stale.iter().filter(|(m, _)| !failed.contains(m)) {
            remove_logged(path);
        }
        if migrating {
            std::fs::remove_file(legacy).map_err(|e| io_message("history remove old file", &e))?;
            log::info!("history: split into month files in {}", store.dir.display());
        }
        Ok(store)
    }

    /// Older months are still being read (the list is not complete yet).
    pub fn loading(&self) -> bool {
        !self.backlog.is_empty()
    }

    /// Read the next older month and put it in front; false when none is left.
    /// A month that cannot be read is skipped for this run (and left alone).
    pub fn load_next(&mut self) -> bool {
        let Some(m) = self.backlog.pop() else {
            return false;
        };
        let loaded = read_month(&self.dir, &m).and_then(|l| {
            if l.redo {
                put(&self.dir, &m, &l.entries.iter().collect::<Vec<_>>())?;
                l.stale.iter().for_each(|p| drop(std::fs::remove_file(p)));
            }
            Ok(l.entries)
        });
        match loaded {
            Ok(es) => {
                self.next_id = self
                    .next_id
                    .max(es.iter().map(|e| e.id).max().unwrap_or(0) + 1);
                self.entries.splice(0..0, es);
            }
            Err(e) => log::warn!("history: {m}: {e}; skipped in this run"),
        }
        self.loading()
    }

    fn month_entries(&self, month: &str) -> Vec<&Entry> {
        let of = |e: &&Entry| month_of(e.at_ms) == month;
        self.entries.iter().filter(of).collect()
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The months a retention of `keep_months` would remove (oldest first), whether
    /// they are in memory or only have a file.
    pub fn expired(&self, keep_months: u32, now_ms: u64) -> Vec<String> {
        let Some(cut) = cutoff(keep_months, now_ms) else {
            return Vec::new();
        };
        let mut all: BTreeSet<String> = month_names(&self.dir)
            .unwrap_or_default()
            .into_iter()
            .collect();
        all.extend(self.entries.iter().map(|e| month_of(e.at_ms)));
        all.into_iter().filter(|m| is_old(m, cut)).collect()
    }

    /// Remove the expired months (their files); returns them.
    pub fn prune(&mut self, keep_months: u32, now_ms: u64) -> Result<Vec<String>, String> {
        let gone = self.expired(keep_months, now_ms);
        for m in &gone {
            self.delete_month(m)?;
        }
        Ok(gone)
    }

    /// The history folder is gone (deleted, an uninstall, a sync tool): make it again and write every month from
    /// memory, so what the list shows is on disk again. Months that were never read (older ones, still in `backlog`)
    /// are not in memory and cannot come back; the backup folder has them (`core::guard`).
    fn heal(&mut self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| io_message("history folder", &e))?;
        let months: BTreeSet<String> = self.entries.iter().map(|e| month_of(e.at_ms)).collect();
        for m in &months {
            put(&self.dir, m, &self.month_entries(m))?;
        }
        self.pending.clear(); // every waiting line is an entry in memory, now in its file
        log::warn!(
            "history folder vanished, rewritten ({} months, {} dictations, {} older months were not read and are lost)",
            months.len(),
            self.entries.len(),
            self.backlog.len()
        );
        Ok(())
    }

    /// Try to write the waiting lines (also at shutdown: one last chance). A missing folder is made again first.
    pub fn write_pending(&mut self) -> Result<(), String> {
        if !self.pending.is_empty() && !self.dir.exists() {
            return self.heal();
        }
        let months: BTreeSet<String> = self.pending.iter().map(|p| p.0.clone()).collect();
        let mut failed = Ok(());
        for m in months {
            let lines = self.pending.iter().filter(|p| p.0 == m);
            let buf: String = lines.map(|p| format!("{}\n", p.1)).collect();
            match append(&month_file(&self.dir, &m), &buf) {
                Ok(()) => self.pending.retain(|p| p.0 != m),
                Err(e) => failed = failed.and(Err(e)),
            }
        }
        failed
    }

    /// Dictations that are in memory but not yet in a file.
    pub fn unsaved(&self) -> usize {
        self.pending.len()
    }

    /// Add one dictation (its `id` is set here) to the file of its month. It
    /// stays in memory even when the disk write fails (see the top of the file).
    pub fn add(&mut self, mut entry: Entry) -> Result<(), String> {
        entry.id = self.next_id;
        entry.pasted = entry.outcome == "pasted";
        self.next_id += 1;
        let json = serde_json::to_string(&entry).map_err(|e| e.to_string());
        let month = month_of(entry.at_ms);
        self.entries.push(entry);
        // Queue the line and write everything that waits. On failure the lines
        // stay queued (at most `PENDING_MAX`).
        self.pending.push((month, seal(&json?)?));
        let over = self.pending.len().saturating_sub(PENDING_MAX);
        self.pending.drain(..over);
        self.write_pending()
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

    /// Remove one entry and rewrite its month file only. Nothing changes on failure.
    pub fn delete(&mut self, id: u64) -> Result<bool, String> {
        let Some(pos) = self.entries.iter().position(|e| e.id == id) else {
            return Ok(false);
        };
        let month = month_of(self.entries[pos].at_ms);
        let mut rest = self.month_entries(&month);
        rest.retain(|e| e.id != id);
        put(&self.dir, &month, &rest)?;
        self.entries.remove(pos);
        self.pending.retain(|p| p.0 != month); // the file now holds what memory holds
        Ok(true)
    }

    /// Merge the dictations of an export of this app. Already here (same time and same text) or older than the
    /// retention: left out. `write` false only counts. The month files are written before memory changes; a failure
    /// changes nothing. The new ones get new ids. Older months must be read first (else duplicates are not seen).
    pub fn import(
        &mut self,
        items: Vec<Entry>,
        (keep_months, now_ms): (u32, u64),
        write: bool,
    ) -> Result<Imported, String> {
        if self.loading() {
            return Err("History is still loading older dictations. Try again in a moment.".into());
        }
        let cut = cutoff(keep_months, now_ms);
        let mut seen: HashSet<(u64, String)> = self
            .entries
            .iter()
            .map(|e| (e.at_ms, e.text.clone()))
            .collect();
        let mut out = Imported::default();
        let mut fresh = Vec::new();
        for e in items {
            if cut.is_some_and(|c| is_old(&month_of(e.at_ms), c)) {
                out.expired += 1;
            } else if seen.insert((e.at_ms, e.text.clone())) {
                fresh.push(e);
            } else {
                out.duplicates += 1;
            }
        }
        out.added = fresh.len();
        if fresh.is_empty() || !write {
            return Ok(out);
        }
        let months: BTreeSet<String> = fresh.iter().map(|e| month_of(e.at_ms)).collect();
        let mut all = self.entries.clone();
        for mut e in fresh {
            e.id = self.next_id;
            self.next_id += 1;
            all.push(e);
        }
        all.sort_by_key(|e| e.at_ms); // stable: dictations of the same time keep their order
        std::fs::create_dir_all(&self.dir).map_err(|e| io_message("history folder", &e))?;
        for m in &months {
            let of: Vec<&Entry> = all.iter().filter(|e| month_of(e.at_ms) == *m).collect();
            put(&self.dir, m, &of)?;
        }
        self.entries = all;
        self.pending.retain(|p| !months.contains(&p.0)); // those months are written whole
        Ok(out)
    }

    /// Remove a whole month (its file); returns how many entries went.
    pub fn delete_month(&mut self, month: &str) -> Result<usize, String> {
        if !is_month(month) {
            return Err(format!("history: '{month}' is not a month"));
        }
        put(&self.dir, month, &[])?;
        remove_leftovers(&self.dir, month);
        self.backlog.retain(|b| b != month);
        let before = self.entries.len();
        self.entries.retain(|e| month_of(e.at_ms) != month);
        self.pending.retain(|p| p.0 != month);
        Ok(before - self.entries.len())
    }

    /// Remove everything, month by month; returns how many entries went.
    pub fn clear(&mut self) -> Result<usize, String> {
        let mut all: BTreeSet<String> = month_names(&self.dir)?.into_iter().collect();
        all.extend(self.entries.iter().map(|e| month_of(e.at_ms)));
        let mut n = 0;
        for m in all {
            n += self.delete_month(&m)?;
        }
        Ok(n)
    }

    /// (month, dictations in memory, bytes on disk), newest month first.
    pub fn months(&self) -> Vec<(String, usize, u64)> {
        let mut by: BTreeMap<String, usize> = Default::default();
        for e in &self.entries {
            *by.entry(month_of(e.at_ms)).or_default() += 1;
        }
        let size = |m: &str| std::fs::metadata(month_file(&self.dir, m)).map_or(0, |f| f.len());
        by.into_iter()
            .rev()
            .map(|(m, n)| (m.clone(), n, size(&m)))
            .collect()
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

    /// Everything is kept (retention 0 = forever).
    fn open(d: &Path) -> Store {
        keep(d, 0, 0)
    }

    /// Open and read the older months too (what the background reading does).
    fn keep(d: &Path, keep_months: u32, now_ms: u64) -> Store {
        let mut s = Store::open(d.join(DIR), &d.join(LEGACY), keep_months, now_ms).unwrap();
        while s.load_next() {}
        s
    }

    /// The month file of the entries `entry()` makes (time 1970-01); its folder exists.
    fn mf(d: &Path) -> PathBuf {
        std::fs::create_dir_all(d.join(DIR)).unwrap();
        month_file(&d.join(DIR), "1970-01")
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
        let mut s = open(&d);
        assert_eq!(s.len(), 0);
        add(&mut s, 1, "eins");
        s.add(entry(2, "zwei", "cancelled")).unwrap();
        drop(s);
        let s = open(&d);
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
        let p = mf(&d);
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
        let mut s = open(&d);
        assert_eq!(s.len(), 2);
        add(&mut s, 1, "c");
        drop(s);
        // the repair made the file clean: three good lines, nothing torn in front of the new one
        let s = open(&d);
        let ids: Vec<u64> = s.all().iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![5, 6, 7]);
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text.lines().count(), 3);
    }

    #[test]
    fn invalid_utf8_does_not_stop_loading() {
        let d = dir("utf8");
        let p = mf(&d);
        let mut bytes = b"{\"id\":1,\"text\":\"ok\"}\n".to_vec();
        bytes.extend_from_slice(&[0xff, 0xfe, b'\n']);
        bytes.extend_from_slice(b"{\"id\":2,\"text\":\"auch\"}\n");
        std::fs::write(&p, bytes).unwrap();
        assert_eq!(open(&d).len(), 2);
    }

    #[test]
    fn search_ignores_case_and_handles_umlauts() {
        let d = dir("search");
        let mut s = open(&d);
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
        let mut s = open(&d);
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
        let mut s = open(&d);
        add(&mut s, 1, "a");
        add(&mut s, 2, "b");
        add(&mut s, 3, "c");
        let id = s.page("b", 0, 1).1[0].id;
        assert!(s.delete(id).unwrap());
        assert!(!s.delete(id).unwrap());
        assert_eq!(s.len(), 2);
        drop(s);
        let s = open(&d);
        assert_eq!(s.page("", 0, 10).1.len(), 2);
        assert_eq!(s.page("b", 0, 10).0, 0);
    }

    #[test]
    fn delete_month_removes_copies_tmp_and_old_name() {
        let d = dir("leftovers");
        let md = month_dir(&d);
        std::fs::create_dir_all(&md).unwrap();
        let mine = [
            "history-1970-01-January.jsonl",
            "history-1970-01-January.jsonl.bad-5",
            "history-1970-01-January.jsonl.tmp",
            "1970-01.jsonl",
            "1970-01.jsonl.bad-7",
        ];
        let other = [
            "history-1970-02-February.jsonl",
            "history-1970-02-February.jsonl.bad-5",
        ];
        let mut s = Store::open(md.clone(), &d.join(LEGACY), 0, 0).unwrap();
        for n in mine.iter().chain(&other) {
            std::fs::write(md.join(n), "x").unwrap();
        }
        s.delete_month("1970-01").unwrap();
        assert!(mine.iter().all(|n| !md.join(n).exists()));
        assert!(other.iter().all(|n| md.join(n).exists()));
    }

    #[test]
    fn clear_empties_memory_and_file() {
        let d = dir("clear");
        let p = mf(&d);
        let mut s = open(&d);
        add(&mut s, 1, "a");
        add(&mut s, 2, "b");
        assert_eq!(s.clear().unwrap(), 2);
        assert_eq!(s.len(), 0);
        assert!(!p.exists(), "no month file is left");
        add(&mut s, 3, "c");
        assert_eq!(open(&d).len(), 1);
    }

    #[test]
    fn unreadable_file_is_an_error_not_a_wipe() {
        // a directory where a file should be: read fails with something other than NotFound
        let d = dir("unreadable");
        std::fs::create_dir_all(d.join(LEGACY)).unwrap();
        assert!(Store::open(d.join(DIR), &d.join(LEGACY), 0, 0).is_err());
        let d = dir("unreadable2");
        std::fs::create_dir_all(month_file(&d.join(DIR), "2026-11")).unwrap();
        assert!(Store::open(d.join(DIR), &d.join(LEGACY), 0, 0).is_err());
    }

    #[test]
    fn lines_that_could_not_be_written_wait_and_follow_in_order() {
        let d = dir("pending");
        let p = mf(&d);
        let mut s = open(&d);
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
        let s = open(&d);
        let t: Vec<_> = s.all().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["eins", "zwei", "drei", "vier"]);
        assert_eq!(s.all()[2].outcome, "dropped");
    }

    #[test]
    fn delete_ends_the_wait_and_a_repeated_line_loads_once() {
        let d = dir("repeat");
        let p = mf(&d);
        let line = |id: u64| {
            format!("{{\"id\":{id},\"at_ms\":1,\"duration_ms\":2,\"language\":null,\"raw\":\"r\",\"text\":\"t{id}\",\"pasted\":false}}
")
        };
        // a write that went half through and was retried
        std::fs::write(&p, format!("{}{}{}{}", line(1), line(2), line(1), line(2))).unwrap();
        let mut s = open(&d);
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
        let p = mf(&d);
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
        let mut s = open(&d);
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
        let s = open(&d);
        assert_eq!(s.all().iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn a_new_entry_keeps_every_field_through_the_file() {
        let d = dir("fields");
        let mut s = open(&d);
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
        let got = open(&d).all()[0].clone();
        e.id = got.id;
        e.pasted = true;
        assert_eq!(got, e);
    }

    /// The `.bad-` copies, next to the single file or inside the month folder.
    fn asides(d: &Path) -> Vec<PathBuf> {
        let rd = |d: &Path| std::fs::read_dir(d).map(|r| r.flatten().collect::<Vec<_>>());
        let all = rd(d)
            .unwrap()
            .into_iter()
            .chain(rd(&d.join(DIR)).unwrap_or_default());
        all.map(|e| e.path())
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
        let p = mf(&d);
        let mut s = open(&d);
        add(&mut s, 1, "Geheimer Satz eins");
        add(&mut s, 2, "Zwei äöü");
        drop(s);
        let bytes = std::fs::read(&p).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        // Not "raw": three letters turn up in random base64 now and then (failed 2026-11-29).
        assert!(!text.contains("Geheim") && !text.contains('{'));
        assert!(text.lines().all(|l| l.starts_with(PREFIX)));
        assert_eq!(text.lines().count(), 2);
        let s = open(&d);
        let t: Vec<_> = s.all().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["Geheimer Satz eins", "Zwei äöü"]);
        assert!(asides(&d).is_empty());
    }

    #[test]
    fn a_plain_file_is_read_once_and_rewritten_encrypted() {
        let d = dir("migrate");
        let p = mf(&d);
        let plain = |id: u64, t: &str| {
            format!("{{\"id\":{id},\"at_ms\":5,\"text\":\"{t}\",\"raw\":\"r\",\"outcome\":\"pasted\"}}\n")
        };
        std::fs::write(
            &p,
            format!("{}{}", plain(1, "alt eins"), plain(2, "alt zwei")),
        )
        .unwrap();
        let mut s = open(&d);
        assert_eq!(s.len(), 2);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("alt") && text.lines().all(|l| l.starts_with(PREFIX)));
        assert!(!p.with_extension("jsonl.tmp").exists());
        assert!(asides(&d).is_empty(), "nothing failed, nothing to keep");
        add(&mut s, 3, "neu");
        drop(s);
        let s = open(&d);
        assert_eq!(s.all().iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(s.all()[0].text, "alt eins");
    }

    const SEP: u64 = 1_789_473_600_000; // 2026-09-15 12:00 UTC
    const OCT: u64 = 1_791_028_800_000; // 2026-10-03
    const NOV: u64 = 1_795_521_600_000; // 2026-11-24

    fn at(ms: u64, text: &str) -> Entry {
        Entry {
            at_ms: ms,
            ..entry(1, text, "pasted")
        }
    }

    /// The single file of an older version: plain and encrypted lines mixed, three months,
    /// not in time order (ids 1 to 6).
    fn legacy_fixture(d: &Path) -> PathBuf {
        let p = d.join(LEGACY);
        let rows = [
            (1, SEP, true),
            (2, OCT, false),
            (3, NOV, true),
            (4, SEP + 1000, false),
            (5, NOV + 1000, true),
            (6, OCT + 1000, false),
        ];
        let mut text = String::new();
        for (id, ms, plain) in rows {
            let e = Entry {
                id,
                ..at(ms, &format!("t{id}"))
            };
            let json = serde_json::to_string(&e).unwrap();
            text += &(if plain { json } else { seal(&json).unwrap() } + "\n");
        }
        std::fs::write(&p, text).unwrap();
        p
    }

    fn month_dir(d: &Path) -> PathBuf {
        d.join(DIR)
    }

    fn text_of(d: &Path, m: &str) -> String {
        std::fs::read_to_string(month_file(&month_dir(d), m)).unwrap()
    }

    fn files(d: &Path) -> Vec<String> {
        month_names(&month_dir(d)).unwrap()
    }

    #[test]
    fn month_names_are_utc_and_strict() {
        assert_eq!(
            (
                month_of(SEP).as_str(),
                month_of(NOV).as_str(),
                month_of(0).as_str()
            ),
            ("2026-09", "2026-11", "1970-01")
        );
        assert_eq!(month_of(1_793_491_140_000), "2026-10"); // 23:59 UTC on the 31st
        assert_eq!(month_of(1_793_491_200_000), "2026-11"); // midnight
        for ok in ["2026-11", "1970-01"] {
            assert!(is_month(ok), "{ok}");
        }
        for bad in [
            "",
            "2026-1",
            "2026-111",
            "../2026-11",
            "2026_11",
            "abcd-ef",
            "2026-11.jsonl",
            "2026-00",
            "2026-13",
        ] {
            assert!(!is_month(bad), "{bad}");
        }
    }

    #[test]
    fn month_files_are_named_for_what_they_hold() {
        let dir = Path::new("h");
        let name = |m: &str| {
            month_file(dir, m)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(name("2026-11"), "history-2026-11-November.jsonl");
        assert_eq!(name("2026-01"), "history-2026-01-January.jsonl");
        assert_eq!(name("2027-12"), "history-2027-12-December.jsonl");
        assert_eq!(name("1970-01"), "history-1970-01-January.jsonl");
    }

    #[test]
    fn files_with_the_first_names_are_renamed_at_start() {
        let d = dir("rename");
        legacy_fixture(&d);
        drop(open(&d));
        let md = month_dir(&d);
        // the first version called them 2026-10.jsonl: put two back under that name
        let (oct, nov) = (month_file(&md, "2026-10"), month_file(&md, "2026-11"));
        std::fs::rename(&oct, md.join("2026-10.jsonl")).unwrap();
        // November exists under both names: the old one holds a line the new one lacks
        let extra = at(NOV + 9000, "nur im alten");
        let line = seal(&serde_json::to_string(&Entry { id: 9, ..extra }).unwrap()).unwrap();
        std::fs::copy(&nov, md.join("2026-11.jsonl")).unwrap();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(md.join("2026-11.jsonl"))
            .unwrap();
        f.write_all(format!("{line}\n").as_bytes()).unwrap();
        drop(f);
        let before_oct = std::fs::read_to_string(md.join("2026-10.jsonl")).unwrap();
        let s = open(&d);
        assert_eq!(s.len(), 7, "nothing lost, nothing doubled");
        assert_eq!(files(&d), ["2026-09", "2026-10", "2026-11"]);
        assert!(!md.join("2026-10.jsonl").exists() && !md.join("2026-11.jsonl").exists());
        assert_eq!(
            std::fs::read_to_string(&oct).unwrap(),
            before_oct,
            "renamed, not rewritten"
        );
        assert_eq!(
            text_of(&d, "2026-11").lines().count(),
            3,
            "merged into the new name"
        );
        // only the new names are left in the folder
        let names: Vec<_> = std::fs::read_dir(&md)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| n.starts_with("history-")), "{names:?}");
    }

    #[test]
    fn a_single_file_is_split_into_months_and_removed() {
        let d = dir("split");
        let legacy = legacy_fixture(&d);
        let mut s = open(&d);
        assert!(
            !legacy.exists(),
            "removed after all month files are written"
        );
        assert_eq!(files(&d), ["2026-09", "2026-10", "2026-11"]);
        // oldest month first in memory, ids kept, the order inside a month kept
        let t: Vec<_> = s.all().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["t1", "t4", "t2", "t6", "t3", "t5"]);
        for m in ["2026-09", "2026-10", "2026-11"] {
            let text = text_of(&d, m);
            assert_eq!(text.lines().count(), 2, "{m}");
            assert!(
                text.lines().all(|l| l.starts_with(PREFIX)),
                "{m}: encrypted"
            );
        }
        assert!(
            asides(&d).is_empty()
                && !month_file(&month_dir(&d), "2026-10")
                    .with_extension("jsonl.tmp")
                    .exists()
        );
        let months: Vec<_> = s.months().iter().map(|m| (m.0.clone(), m.1)).collect();
        assert_eq!(
            months,
            [
                ("2026-11".to_string(), 2),
                ("2026-10".to_string(), 2),
                ("2026-09".to_string(), 2)
            ]
        );
        // ids go on after the highest one
        add(&mut s, 1, "neu");
        assert_eq!(s.all().last().unwrap().id, 7);
        drop(s);
        // a second start finds the same and makes no copy
        let s = open(&d);
        assert_eq!(s.len(), 7);
        assert!(asides(&d).is_empty());
    }

    /// Two entries in each of September, October and November, ids 1 to 6 in time order.
    fn three_months(d: &Path) {
        let mut s = open(d);
        for (n, ms) in [
            (1, SEP),
            (2, SEP + 1000),
            (3, OCT),
            (4, OCT + 1000),
            (5, NOV),
            (6, NOV + 1000),
        ] {
            s.add(at(ms, &format!("t{n}"))).unwrap();
        }
    }

    #[test]
    fn only_the_newest_month_is_read_at_start_the_rest_follows_newest_first() {
        let d = dir("lazy");
        three_months(&d);
        let mut s = Store::open(d.join(DIR), &d.join(LEGACY), 0, 0).unwrap();
        let texts = |s: &Store| s.all().iter().map(|e| e.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&s), ["t5", "t6"], "November only");
        assert!(s.loading());
        // a dictation arriving meanwhile gets an id above everything and is kept
        s.add(at(NOV + 9000, "jetzt")).unwrap();
        assert!(s.load_next(), "October read, September left");
        assert_eq!(texts(&s), ["t3", "t4", "t5", "t6", "jetzt"]);
        assert!(!s.load_next(), "September read, nothing left");
        assert_eq!(texts(&s), ["t1", "t2", "t3", "t4", "t5", "t6", "jetzt"]);
        assert!(!s.loading());
        assert_eq!(s.all().last().unwrap().id, 7);
        assert!(!s.load_next(), "nothing to do when everything is read");
        // a month that is not read yet can be deleted: file gone, never loaded
        drop(s);
        let mut s = Store::open(d.join(DIR), &d.join(LEGACY), 0, 0).unwrap();
        assert_eq!(s.delete_month("2026-10").unwrap(), 0);
        assert!(!s.load_next(), "only September was left");
        assert_eq!(texts(&s), ["t1", "t2", "t5", "t6", "jetzt"]);
        assert_eq!(files(&d), ["2026-09", "2026-11"]);
    }

    #[test]
    fn a_damaged_older_month_is_tidied_when_it_is_read() {
        let d = dir("lazybad");
        legacy_fixture(&d);
        drop(open(&d));
        let sep = month_file(&month_dir(&d), "2026-09");
        let mut text = std::fs::read_to_string(&sep).unwrap();
        text.push_str(&format!("{PREFIX}{}\n", b64(b"not a dpapi blob")));
        std::fs::write(&sep, &text).unwrap();
        let mut s = Store::open(d.join(DIR), &d.join(LEGACY), 0, 0).unwrap();
        assert!(asides(&d).is_empty(), "September is not read yet");
        while s.load_next() {}
        assert_eq!(s.len(), 6);
        assert_eq!(asides(&d).len(), 1);
        assert_eq!(text_of(&d, "2026-09").lines().count(), 2);
    }

    #[test]
    fn a_failed_split_leaves_the_original_and_the_next_start_finishes() {
        let d = dir("splitfail");
        let legacy = legacy_fixture(&d);
        let original = std::fs::read(&legacy).unwrap();
        // the temp file of October cannot be written: a folder is in its place
        let block = month_file(&month_dir(&d), "2026-10").with_extension("jsonl.tmp");
        std::fs::create_dir_all(&block).unwrap();
        assert!(Store::open(month_dir(&d), &legacy, 0, 0).is_err());
        assert_eq!(std::fs::read(&legacy).unwrap(), original, "untouched");
        std::fs::remove_dir(&block).unwrap();
        // September was written by the failed run; the second run merges, nothing doubles
        let s = open(&d);
        assert_eq!(s.len(), 6);
        assert!(!legacy.exists());
        assert_eq!(files(&d), ["2026-09", "2026-10", "2026-11"]);
        assert_eq!(text_of(&d, "2026-09").lines().count(), 2);
    }

    #[test]
    fn a_damaged_line_of_the_single_file_is_kept_aside_once() {
        let d = dir("splitbad");
        let legacy = legacy_fixture(&d);
        let mut text = std::fs::read_to_string(&legacy).unwrap();
        text.push_str(&format!("{PREFIX}{}\n", b64(b"not a dpapi blob")));
        std::fs::write(&legacy, &text).unwrap();
        let s = open(&d);
        assert_eq!(s.len(), 6);
        let kept = asides(&d);
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), text);
        assert!(!legacy.exists());
    }

    #[test]
    fn an_entry_is_appended_to_the_file_of_its_month_only() {
        let d = dir("append");
        legacy_fixture(&d);
        drop(open(&d));
        let before = (
            text_of(&d, "2026-09"),
            text_of(&d, "2026-10"),
            text_of(&d, "2026-11"),
        );
        let mut s = open(&d);
        s.add(at(NOV + 5000, "neu im November")).unwrap();
        assert_eq!(text_of(&d, "2026-09"), before.0);
        assert_eq!(text_of(&d, "2026-10"), before.1);
        let nov = text_of(&d, "2026-11");
        assert!(nov.starts_with(&before.2) && nov.lines().count() == 3);
        // an entry of a month without a file makes the file
        s.add(at(NOV + 10 * 86_400_000, "Dezember")).unwrap();
        assert_eq!(files(&d), ["2026-09", "2026-10", "2026-11", "2026-12"]);
        assert_eq!(text_of(&d, "2026-11"), nov);
        drop(s);
        assert_eq!(open(&d).len(), 8);
    }

    #[test]
    fn deleting_an_entry_rewrites_only_its_month() {
        let d = dir("delmonth1");
        legacy_fixture(&d);
        let mut s = open(&d);
        let before = (
            text_of(&d, "2026-09"),
            text_of(&d, "2026-10"),
            text_of(&d, "2026-11"),
        );
        let id = s.page("t2", 0, 1).1[0].id; // October
        assert!(s.delete(id).unwrap());
        assert_eq!(text_of(&d, "2026-09"), before.0, "September untouched");
        assert_eq!(text_of(&d, "2026-11"), before.2, "November untouched");
        assert_ne!(text_of(&d, "2026-10"), before.1);
        assert_eq!(text_of(&d, "2026-10").lines().count(), 1);
        // the last entry of a month takes the file with it
        let id = s.page("t6", 0, 1).1[0].id;
        assert!(s.delete(id).unwrap());
        assert_eq!(files(&d), ["2026-09", "2026-11"]);
        drop(s);
        assert_eq!(open(&d).len(), 4);
    }

    #[test]
    fn a_month_can_be_deleted_and_nothing_else_is() {
        let d = dir("delmonth2");
        legacy_fixture(&d);
        let mut s = open(&d);
        let (sep, nov) = (text_of(&d, "2026-09"), text_of(&d, "2026-11"));
        assert_eq!(s.delete_month("2026-10").unwrap(), 2);
        assert_eq!(files(&d), ["2026-09", "2026-11"]);
        assert_eq!((text_of(&d, "2026-09"), text_of(&d, "2026-11")), (sep, nov));
        assert_eq!(s.len(), 4);
        assert_eq!(s.page("t2", 0, 5).0 + s.page("t6", 0, 5).0, 0);
        // a month that is not there removes nothing; anything that is not a month is refused
        assert_eq!(s.delete_month("2025-01").unwrap(), 0);
        for bad in ["..", "../history", "2026-1", "2026-10.jsonl"] {
            assert!(s.delete_month(bad).is_err(), "{bad}");
        }
        assert_eq!(s.months().len(), 2);
        assert!(
            s.months().iter().all(|m| m.2 > 0),
            "sizes come from the files"
        );
        drop(s);
        assert_eq!(open(&d).len(), 4);
        // clear removes every month file
        let mut s = open(&d);
        assert_eq!(s.clear().unwrap(), 4);
        assert!(files(&d).is_empty() && s.months().is_empty());
    }

    #[test]
    fn months_older_than_the_retention_are_removed_at_start() {
        let d = dir("retention");
        legacy_fixture(&d); // September, October, November 2026 (now: 24 November)
                            // 12 months: nothing goes; 0: forever
        for k in [12, 0] {
            drop(keep(&d, k, NOV));
            assert_eq!(files(&d), ["2026-09", "2026-10", "2026-11"], "keep {k}");
        }
        let (oct, nov) = (text_of(&d, "2026-10"), text_of(&d, "2026-11"));
        // 1 month: this month and the one before; September goes, its file with it
        let s = keep(&d, 1, NOV);
        assert_eq!(files(&d), ["2026-10", "2026-11"]);
        assert_eq!(s.len(), 4);
        assert_eq!(
            (text_of(&d, "2026-10"), text_of(&d, "2026-11")),
            (oct, nov),
            "kept files untouched"
        );
        assert!(asides(&d).is_empty());
        // the boundary is by month: 1 December, 1 month = November stays, October goes
        let dec = NOV + 7 * 86_400_000;
        assert_eq!(month_of(dec), "2026-12");
        drop(s);
        let s = keep(&d, 1, dec);
        assert_eq!(files(&d), ["2026-11"]);
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn the_retention_applies_while_the_split_runs_too() {
        let d = dir("retention-split");
        legacy_fixture(&d);
        let s = keep(&d, 1, NOV);
        assert_eq!(
            files(&d),
            ["2026-10", "2026-11"],
            "September is never written"
        );
        assert_eq!(s.len(), 4);
        assert!(!d.join(LEGACY).exists());
    }

    #[test]
    fn expired_months_are_listed_and_pruned_on_request() {
        let d = dir("prune");
        legacy_fixture(&d);
        let mut s = open(&d);
        assert!(s.expired(0, NOV).is_empty(), "forever expires nothing");
        assert!(s.expired(12, NOV).is_empty());
        assert_eq!(s.expired(1, NOV), ["2026-09"]);
        assert_eq!(s.expired(0, NOV + 1), Vec::<String>::new());
        let nov = text_of(&d, "2026-11");
        assert_eq!(s.expired(1, NOV + 10 * 86_400_000), ["2026-09", "2026-10"]);
        // listing changes nothing
        assert_eq!(files(&d).len(), 3);
        assert_eq!(s.prune(1, NOV).unwrap(), ["2026-09"]);
        assert_eq!(files(&d), ["2026-10", "2026-11"]);
        assert_eq!(s.len(), 4);
        assert_eq!(text_of(&d, "2026-11"), nov);
        assert!(
            s.prune(1, NOV).unwrap().is_empty(),
            "nothing left to remove"
        );
        // entries without a time (1970-01) never expire
        std::fs::write(month_file(&month_dir(&d), "1970-01"), "").unwrap();
        assert!(!s.expired(1, NOV).contains(&"1970-01".to_string()));
        // a month that only has a file (not in memory) is listed too
        std::fs::write(month_file(&month_dir(&d), "2025-01"), "").unwrap();
        assert_eq!(s.expired(12, NOV), ["2025-01"]);
    }

    #[test]
    fn a_torn_end_of_a_month_file_gets_a_newline_before_the_next_line() {
        let d = dir("tornappend");
        let mut s = open(&d);
        s.add(at(NOV, "eins")).unwrap();
        let p = month_file(&month_dir(&d), "2026-11");
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(b"dp1:abc").unwrap(); // a write that went half through
        drop(f);
        s.add(at(NOV + 1000, "zwei")).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text.lines().count(), 3);
        drop(s);
        assert_eq!(open(&d).len(), 2);
    }

    #[test]
    fn a_line_that_does_not_decrypt_is_kept_aside_not_deleted() {
        let d = dir("badline");
        let p = mf(&d);
        let mut s = open(&d);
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
        let s = open(&d);
        let t: Vec<_> = s.all().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(t, ["t1", "t3"]);
        let kept = asides(&d);
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), damaged);
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 2);
        drop(s);
        // clean now: the next start makes no second copy
        open(&d);
        assert_eq!(asides(&d).len(), 1);
    }

    #[test]
    fn a_torn_last_line_is_not_a_failed_decryption() {
        let d = dir("torn");
        let p = mf(&d);
        let mut s = open(&d);
        add(&mut s, 1, "eins");
        add(&mut s, 2, "zwei");
        drop(s);
        let mut text = std::fs::read_to_string(&p).unwrap();
        text.truncate(text.len() - 20); // a crash in the middle of the last line
        std::fs::write(&p, text).unwrap();
        let s = open(&d);
        assert_eq!(s.len(), 1);
        assert!(asides(&d).is_empty());
    }

    #[test]
    fn a_deleted_entry_is_gone_from_the_encrypted_file() {
        let d = dir("deleteenc");
        let p = mf(&d);
        let mut s = open(&d);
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
        let s = open(&d);
        assert_eq!(s.page("geht", 0, 10).0, 0);
        assert_eq!(s.page("bleibt", 0, 10).0, 1);
    }

    /// A year at the owner's rate (about 35,000 dictations): how long the start takes.
    /// Not run by default: `cargo test --release a_year -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn a_year_of_history_opens_fast() {
        let d = dir("year");
        std::fs::create_dir_all(d.join(DIR)).unwrap();
        let first = 1_765_800_000_000u64; // 2025-12-15
        let (months, per) = (12u64, 3334u64);
        let t = std::time::Instant::now();
        for i in 0..months {
            let base = first + i * 2_629_800_000;
            let es: Vec<Entry> = (0..per)
                .map(|j| Entry {
                    id: i * per + j + 1,
                    at_ms: base + j * 60_000,
                    duration_ms: 4200,
                    language: Some("de".into()),
                    raw: "ähm das ist ein ziemlich langer Beispielsatz den ich gerade diktiert habe damit der Eintrag so groß wird wie ein echter".into(),
                    cleaned: Some("das ist ein ziemlich langer Beispielsatz den ich gerade diktiert habe damit der Eintrag so groß wird wie ein echter".into()),
                    text: "Das ist ein ziemlich langer Beispielsatz, den ich gerade diktiert habe, damit der Eintrag so groß wird wie ein echter.".into(),
                    stages: vec![stage("refinement", "changed", None)],
                    transcribe_ms: Some(300),
                    refine_ms: Some(400),
                    whisper_model: Some("ggml-large-v3-turbo.bin".into()),
                    outcome: "pasted".into(),
                    pasted: true,
                    ..Entry::default()
                })
                .collect();
            let refs: Vec<&Entry> = es.iter().collect();
            put(&d.join(DIR), &month_of(base), &refs).unwrap();
        }
        println!("fixture written in {:?}", t.elapsed());
        let bytes: u64 = month_names(&d.join(DIR))
            .unwrap()
            .iter()
            .map(|m| {
                std::fs::metadata(month_file(&d.join(DIR), m))
                    .unwrap()
                    .len()
            })
            .sum();
        let now = first + 11 * 2_629_800_000 + 20 * 86_400_000;
        for run in 1..=2 {
            let t = std::time::Instant::now();
            let mut s = Store::open(d.join(DIR), &d.join(LEGACY), 12, now).unwrap();
            let first = t.elapsed();
            let n = s.len();
            while s.load_next() {}
            println!("open #{run}: newest month {first:?} ({n} entries), all {:?} ({} entries, {} files, {} KB)", t.elapsed(), s.len(), files(&d).len(), bytes / 1024);
            assert!(s.len() as u64 >= months * per - per);
        }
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

    /// 2026-11-21 12:30:15 UTC.
    const T: u64 = 1_795_264_215_000;

    /// A dictation `days` before T.
    fn old(days: u64, text: &str) -> Entry {
        Entry {
            at_ms: T - days * 86_400_000,
            raw: text.into(),
            text: text.into(),
            outcome: "pasted".into(),
            ..Entry::default()
        }
    }

    fn counts(s: &Store) -> Vec<(String, usize)> {
        s.months().into_iter().map(|m| (m.0, m.1)).collect()
    }

    /// The folder is deleted while the app runs (an uninstall, a sync tool): the next write makes it again and puts
    /// every month back from memory; nothing waits in `pending`.
    #[test]
    fn a_vanished_history_folder_is_rewritten_with_every_month() {
        let d = dir("vanish");
        let mut s = open(&d);
        for (days, t) in [
            (70, "sep"),
            (45, "oct"),
            (30, "oct two"),
            (2, "nov"),
            (1, "nov two"),
        ] {
            s.add(old(days, t)).unwrap();
        }
        let mut want = counts(&s);
        assert_eq!(want.len(), 3);
        std::fs::remove_dir_all(d.join(DIR)).unwrap();
        s.add(old(0, "nov three")).unwrap();
        want[0].1 += 1; // newest month first
        assert_eq!(counts(&s), want);
        assert_eq!(s.unsaved(), 0);
        let files = std::fs::read_dir(d.join(DIR)).unwrap().count();
        assert_eq!(files, 3, "one file per month");
        drop(s);
        let s = open(&d);
        assert_eq!(counts(&s), want, "after a restart the same counts");
        assert_eq!(s.len(), 6);
    }

    /// Merging an export: new ones in time order across months, duplicates (same time and text) left out, a second
    /// import adds nothing, and what is merged survives a restart.
    #[test]
    fn import_merges_without_duplicates_and_keeps_time_order() {
        let d = dir("import");
        let mut s = open(&d);
        s.add(old(1, "here")).unwrap();
        let items = vec![
            old(1, "here"),
            old(40, "october"),
            old(0, "today"),
            old(0, "today"),
        ];
        let count = s.import(items.clone(), (0, T), false).unwrap();
        assert_eq!((count.added, count.duplicates), (2, 2));
        assert_eq!(s.len(), 1, "counting writes nothing");
        let done = s.import(items.clone(), (0, T), true).unwrap();
        assert_eq!((done.added, done.duplicates), (2, 2));
        let order: Vec<_> = s.all().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(order, ["october", "here", "today"]);
        let ids: HashSet<u64> = s.all().iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 3, "new ids, all different");
        assert_eq!(
            s.import(items, (0, T), true).unwrap().added,
            0,
            "twice adds nothing"
        );
        drop(s);
        let s = open(&d);
        let order: Vec<_> = s.all().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(order, ["october", "here", "today"]);
        assert_eq!(counts(&s).len(), 2, "two month files");
    }

    /// Dictations older than the retention are not imported (the next start would delete them at once).
    #[test]
    fn import_leaves_out_what_the_retention_would_delete() {
        let d = dir("import-old");
        let mut s = open(&d);
        let r = s
            .import(vec![old(400, "ancient"), old(5, "recent")], (3, T), true)
            .unwrap();
        assert_eq!((r.added, r.expired), (1, 1));
        assert_eq!(s.len(), 1);
    }
}
