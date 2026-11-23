//! Folders, the state file, unpacking, self-tests, activation and rollback.
//!
//! ```text
//! <data>\components\state.json              which version of each component is active
//! <data>\components\downloads\<sha>.part    downloads (resumable)
//! <data>\components\<id>\<version>.staging  unpacking; deleted when found later
//! <data>\components\<id>\<version>\         unpacked and verified (the rename is the commit)
//! <data>\components\<id>\<version>\.tfl-tested   self-test passed
//! <data>\components\<id>\<version>\.tfl-active   last activated here
//! ```
//!
//! A `state.json` that cannot be read goes to `state.json.bad`; the state is
//! rebuilt from the markers and nothing is deleted in that run. A version
//! becomes active only after its self-test passed: activation writes the
//! settings it provides, then `state.json` (tmp + rename) as the commit; until
//! then it stays pending. A failed self-test deletes the new folder and leaves
//! the active one: that is the rollback. One previous version is kept.

use super::fetch;
use super::manifest::{Component, SelfTest};
use crate::core::settings::{Settings, SettingsStore};
use crate::core::{child, engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// One writer of `state.json` at a time, whichever folder it is.
static STATE_LOCK: Mutex<()> = Mutex::new(());

const TESTED: &str = ".tfl-tested";
const ACTIVE: &str = ".tfl-active";
/// Unpacked size cap per archive (zip bomb guard): the biggest pack, CUDA, is 0.7 GB.
const MAX_UNPACKED: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Active {
    pub version: String,
    pub previous: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub active: BTreeMap<String, Active>,
    /// Unpacked versions waiting for an idle moment (id -> version).
    pub pending: BTreeMap<String, String>,
    /// Opt-in components the user picked (CUDA).
    pub opt_in: Vec<String>,
    pub last_check_ms: u64,
    /// Newest manifest sequence accepted on this machine (replay protection).
    pub last_sequence: u64,
    /// Versions whose self-test failed (id -> version): not fetched again
    /// automatically, only when the user asks or the manifest moves on.
    pub failed: BTreeMap<String, String>,
    /// The model the user picked per setting (setting -> id); none: the default.
    pub chosen: BTreeMap<String, String>,
}

impl State {
    /// Every id and version must be a plain folder name: a state file that
    /// names `..` or a path is treated as broken (quarantine, rebuild).
    fn check(&self) -> Result<(), String> {
        let names = self
            .active
            .iter()
            .flat_map(|(k, a)| [Some(k), Some(&a.version), a.previous.as_ref()])
            .chain(
                self.pending
                    .iter()
                    .chain(&self.failed)
                    .chain(&self.chosen)
                    .flat_map(|(k, v)| [Some(k), Some(v)]),
            )
            .chain(self.opt_in.iter().map(Some))
            .flatten();
        for n in names {
            if !super::manifest::safe_name(n) {
                return Err(format!("unsafe name {n:?}"));
            }
        }
        Ok(())
    }
}

pub struct Layout {
    pub root: PathBuf,
}

impl Layout {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            root: data_dir.join("components"),
        }
    }
    pub fn version_dir(&self, id: &str, version: &str) -> PathBuf {
        self.root.join(id).join(version)
    }
    pub fn part(&self, sha256: &str) -> PathBuf {
        self.root.join("downloads").join(format!("{sha256}.part"))
    }
    fn state_file(&self) -> PathBuf {
        self.root.join("state.json")
    }
    pub fn load(&self) -> State {
        self.load_checked().0
    }
    /// The state, and `true` when it had to be rebuilt from the folders (a
    /// broken or missing file next to installed versions). After a rebuild
    /// nothing may be cleaned up in the same run.
    pub fn load_checked(&self) -> (State, bool) {
        let file = self.state_file();
        match std::fs::read_to_string(&file) {
            Ok(t) => match serde_json::from_str::<State>(&t)
                .map_err(|e| e.to_string())
                .and_then(|s| s.check().map(|()| s))
            {
                Ok(s) => (s, false),
                Err(e) => {
                    log::warn!("updater: state.json unreadable ({e}); kept as state.json.bad, rebuilt from the folders");
                    let _ = std::fs::rename(&file, file.with_extension("json.bad"));
                    self.rebuild()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !self.any_versions() => {
                (State::default(), false)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.rebuild(),
            // Locked or unreadable for now: use nothing, delete nothing.
            Err(_) => (State::default(), true),
        }
    }
    fn any_versions(&self) -> bool {
        std::fs::read_dir(&self.root).is_ok_and(|mut d| {
            d.any(|e| e.is_ok_and(|e| e.path().is_dir() && e.file_name() != "downloads"))
        })
    }
    /// Active and previous version per component from the markers: the
    /// newest `.tfl-active`, else the highest tested version.
    fn rebuild(&self) -> (State, bool) {
        let mut st = State::default();
        for e in std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
        {
            let id = e.file_name().to_string_lossy().to_string();
            if id == "downloads" || !e.path().is_dir() {
                continue;
            }
            let mut tested: Vec<(Option<std::time::SystemTime>, String)> =
                std::fs::read_dir(e.path())
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|v| v.path().join(TESTED).is_file())
                    .map(|v| {
                        let mark = std::fs::metadata(v.path().join(ACTIVE))
                            .and_then(|m| m.modified())
                            .ok();
                        (mark, v.file_name().to_string_lossy().to_string())
                    })
                    .collect();
            tested.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| super::manifest::compare_versions(&b.1, &a.1))
            });
            let mut it = tested.into_iter().map(|(_, v)| v);
            if let Some(version) = it.next() {
                st.active.insert(
                    id,
                    Active {
                        version,
                        previous: it.next(),
                    },
                );
            }
        }
        if let Err(e) = self.save(&st) {
            log::warn!("updater: cannot write the rebuilt state: {e}");
        }
        (st, true)
    }
    /// Held by every read-modify-write of the state file, so a picker click
    /// and a running check never put back what the other one replaced. Not
    /// reentrant: `edit` takes it itself, `save` and `load` do not.
    pub fn guard(&self) -> MutexGuard<'static, ()> {
        use crate::core::Lock;
        STATE_LOCK.locked()
    }
    /// Change the state on disk: read, change and write as one step.
    pub fn edit<R>(&self, f: impl FnOnce(&mut State) -> R) -> Result<R, String> {
        let _g = self.guard();
        let mut st = self.load();
        let out = f(&mut st);
        self.save(&st)?;
        Ok(out)
    }
    pub fn save(&self, s: &State) -> Result<(), String> {
        std::fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        let tmp = self.state_file().with_extension("json.tmp");
        let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, self.state_file()).map_err(|e| e.to_string())
    }
    /// The active, unpacked folder of `id`, if any (see `checked_dir`).
    pub fn active_dir(&self, s: &State, id: &str) -> Option<PathBuf> {
        let a = s.active.get(id)?;
        self.checked_dir(id, &a.version)
    }
    /// A version folder that is really ours: plain names, inside the
    /// components folder after links are resolved, self-test passed.
    pub fn checked_dir(&self, id: &str, version: &str) -> Option<PathBuf> {
        use super::manifest::safe_name;
        if !safe_name(id) || !safe_name(version) {
            return None;
        }
        let dir = self.version_dir(id, version);
        let real = dir.canonicalize().ok()?;
        let root = self.root.canonicalize().ok()?;
        (real.starts_with(&root) && real.join(TESTED).is_file()).then_some(dir)
    }
    pub fn owns(&self, p: &Path) -> bool {
        p.starts_with(&self.root)
    }
}

/// Everything a run needs to do one component, except the decision when.
pub fn prepare(
    c: &Component,
    l: &Layout,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf, String> {
    let dir = l.version_dir(&c.id, &c.version);
    if dir.is_dir() {
        return Ok(dir);
    }
    let total: u64 = c.files.iter().map(|f| f.size).sum();
    let mut before = 0;
    for f in &c.files {
        let part = l.part(&f.sha256);
        fetch::download(f, &part, cancel, &mut |n| on(before + n, total))?;
        before += f.size;
    }
    let staging = l.root.join(&c.id).join(format!("{}.staging", c.version));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let result = unpack_all(c, l, &staging).and_then(|()| verify_contents(c, &staging, cancel));
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    std::fs::rename(&staging, &dir).map_err(|e| format!("cannot finish {}: {e}", c.id))?;
    for f in &c.files {
        let _ = std::fs::remove_file(l.part(&f.sha256));
    }
    Ok(dir)
}

fn unpack_all(c: &Component, l: &Layout, staging: &Path) -> Result<(), String> {
    for f in &c.files {
        let part = l.part(&f.sha256);
        match (f.unpack.as_str(), &f.name) {
            // A move, not a copy: models are gigabytes and the part is done.
            ("copy", Some(name)) => std::fs::rename(&part, staging.join(name))
                .map_err(|e| format!("cannot move {name}: {e}"))?,
            _ => unzip(&part, staging).map_err(|e| {
                // A broken archive will not get better: download it again next time.
                let _ = std::fs::remove_file(&part);
                format!("{}: {e}", c.id)
            })?,
        }
    }
    Ok(())
}

/// Every entry must stay inside `dest` (no `..`, no absolute paths, no links).
pub fn unzip(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("broken archive: {e}"))?;
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("broken archive: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(format!("unsafe archive entry {:?}", entry.name()));
        };
        if entry.is_symlink() {
            return Err(format!("link in archive: {}", rel.display()));
        }
        let out = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        total += entry.size();
        if total > MAX_UNPACKED {
            return Err("archive unpacks to more than 4 GB".into());
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        // zip checks each entry's CRC-32 at the end of the read.
        let size = entry.size();
        std::io::copy(&mut (&mut entry).take(size + 1), &mut w)
            .map_err(|e| format!("broken archive entry {}: {e}", rel.display()))?;
    }
    Ok(())
}

fn verify_contents(c: &Component, dir: &Path, cancel: &AtomicBool) -> Result<(), String> {
    for x in &c.contents {
        let p = dir.join(&x.name);
        let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        if len != x.size || fetch::sha256_file(&p, cancel)? != x.sha256 {
            return Err(format!("{}: {} does not match the manifest", c.id, x.name));
        }
    }
    Ok(())
}

/// Run the component's self-test in `dir`; mark the folder on success,
/// delete it on failure (the active version stays: rollback).
pub fn test(c: &Component, dir: &Path, settings: &Settings, log_dir: &Path) -> Result<(), String> {
    if dir.join(TESTED).is_file() {
        return Ok(());
    }
    let t = Instant::now();
    let r = match &c.selftest {
        SelfTest::File => Ok(()),
        SelfTest::WhisperServer { exe, model_setting } => model_for(settings, model_setting)
            .and_then(|m| whisper_test(&dir.join(exe), &m, log_dir)),
        SelfTest::LlamaServer { exe, model_setting } => {
            model_for(settings, model_setting).and_then(|m| llama_test(&dir.join(exe), &m, log_dir))
        }
    };
    match r {
        Ok(()) => {
            log::info!(
                "updater: {} {} self-test ok in {} ms",
                c.id,
                c.version,
                t.elapsed().as_millis()
            );
            std::fs::write(dir.join(TESTED), b"ok").map_err(|e| e.to_string())
        }
        Err(e) => {
            log::warn!("updater: {} {} self-test failed: {e}", c.id, c.version);
            let _ = std::fs::remove_dir_all(dir);
            Err(format!(
                "{} {} failed its self-test, the previous version stays: {e}",
                c.title, c.version
            ))
        }
    }
}

/// The model the engine is tested with: the setting the model component
/// fills, else the core's own resolution (env, dev default).
fn model_for(settings: &Settings, setting: &str) -> Result<PathBuf, String> {
    let v = serde_json::to_value(settings).unwrap_or(Value::Null);
    let set = get_path(&v, setting)
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .filter(|p| p.is_file());
    let model = match set {
        Some(p) => p,
        None if setting == "model_path" => crate::core::engine::resolve_paths(settings).model,
        None => return Err(format!("no model for the self-test ({setting} is not set)")),
    };
    if model.is_file() {
        Ok(model)
    } else {
        Err(format!(
            "model for the self-test not found at {}",
            model.display()
        ))
    }
}

/// Kills the child when the test ends, whatever happened.
struct Kid(Child);
impl Drop for Kid {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(exe: &Path, args: &[&str], model: &Path, log: &Path) -> Result<(Kid, u16), String> {
    let port = child::free_port(0)?;
    let mut cmd = Command::new(exe);
    cmd.arg("-m")
        .arg(model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(args)
        .current_dir(exe.parent().unwrap_or(Path::new(".")));
    let name = exe.display().to_string();
    Ok((Kid(child::spawn_logged(cmd, log, &name)?), port))
}

/// Poll `ok` every 200 ms while the child lives, at most `limit`.
fn wait_for(
    kid: &mut Kid,
    limit: Duration,
    log: &Path,
    ok: impl Fn() -> bool,
) -> Result<(), String> {
    let t = Instant::now();
    loop {
        if let Ok(Some(st)) = kid.0.try_wait() {
            return Err(format!(
                "exited during start ({st}): {}",
                child::log_tail(log)
            ));
        }
        if ok() {
            return Ok(());
        }
        if t.elapsed() > limit {
            return Err(format!("no answer within {} s", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Start, wait for the server page, transcribe 1 s of silence.
fn whisper_test(exe: &Path, model: &Path, log_dir: &Path) -> Result<(), String> {
    let log = log_dir.join("selftest-whisper.log");
    let (mut kid, port) = spawn(exe, &[], model, &log)?;
    let http = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(60))
        .build();
    let page = || {
        http.get(&format!("http://127.0.0.1:{port}/"))
            .call()
            .ok()
            .and_then(|r| r.into_string().ok())
            .is_some_and(|b| b.to_lowercase().contains("whisper.cpp server"))
    };
    wait_for(&mut kid, Duration::from_secs(90), &log, page)?;
    let wav = engine::encode_wav(&vec![0.0; 16_000]);
    engine::post_inference(port, &wav, "en", None, Duration::from_secs(60)).map(drop)
}

/// Start with the model, wait until `/health` says 200.
fn llama_test(exe: &Path, model: &Path, log_dir: &Path) -> Result<(), String> {
    let log = log_dir.join("selftest-llama.log");
    let (mut kid, port) = spawn(
        exe,
        &["-c", "512", "--parallel", "1", "-ngl", "99", "--no-webui"],
        model,
        &log,
    )?;
    let http = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(2))
        .build();
    wait_for(&mut kid, Duration::from_secs(120), &log, || {
        http.get(&format!("http://127.0.0.1:{port}/health"))
            .call()
            .is_ok_and(|r| r.status() == 200)
    })
}

pub fn get_path<'a>(v: &'a Value, dotted: &str) -> Option<&'a Value> {
    dotted
        .split('.')
        .try_fold(v, |v, k| v.get(k))
        .filter(|v| !v.is_null())
}

pub fn patch_for(dotted: &str, value: Value) -> Value {
    dotted
        .rsplit('.')
        .fold(value, |inner, key| json!({ key: inner }))
}

/// Make `id` at `version` active: the settings it provides, then
/// `state.json` (the commit point). A setting the user pointed somewhere else is left alone.
/// Returns the settings that were kept as the user set them. `write` false:
/// install only (a model that is downloaded but not picked fills nothing).
pub fn activate(
    c: &Component,
    l: &Layout,
    settings: &SettingsStore,
    write: bool,
) -> Result<Vec<String>, String> {
    let _g = l.guard();
    let (mut st, rebuilt) = l.load_checked();
    let prev = st.active.get(&c.id).map(|a| a.version.clone());
    let prev_active = prev.clone();
    if prev.as_deref() != Some(c.version.as_str()) {
        st.active.insert(
            c.id.clone(),
            Active {
                version: c.version.clone(),
                previous: prev.or_else(|| st.active.get(&c.id).and_then(|a| a.previous.clone())),
            },
        );
    }
    st.pending.remove(&c.id);
    st.failed.remove(&c.id);
    // Settings first: if they fail, state.json still names the old version
    // and the new one stays pending. If state.json then fails, the settings
    // go back to the old version.
    let kept = match write {
        true => apply_settings(c, &l.version_dir(&c.id, &c.version), l, settings)?,
        false => Vec::new(),
    };
    if let Err(e) = l.save(&st) {
        if let Some(old) = prev_active
            .as_deref()
            .filter(|_| write)
            .and_then(|v| l.checked_dir(&c.id, v).map(|d| (v, d)))
        {
            let mut back = c.clone();
            back.version = old.0.to_string();
            let _ = apply_settings(&back, &old.1, l, settings);
        }
        return Err(format!(
            "cannot record {} {} as active: {e}",
            c.id, c.version
        ));
    }
    mark_active(l, &c.id, &c.version);
    if !rebuilt {
        cleanup(l, &c.id, &st);
    }
    log::info!("updater: {} {} active", c.id, c.version);
    Ok(kept)
}

/// Settings the core resolves through `Module::resolve_path` (env, the
/// user's setting, the installed component, the dev default). They are not
/// written: the settings file holds only what the user chose.
pub const CORE_KEYS: &[&str] = &["engine_dir", "model_path"];

/// The path `key` gets from the active components in `comps`; a later
/// component wins (CUDA after Vulkan). Only existing paths.
pub fn provided(comps: &[&Component], st: &State, l: &Layout, key: &str) -> Option<PathBuf> {
    comps
        .iter()
        .filter_map(|c| {
            let dir = l.active_dir(st, &c.id)?;
            let p = c.provides.iter().find(|p| p.setting == key)?;
            Some(if p.path.is_empty() {
                dir
            } else {
                dir.join(&p.path)
            })
        })
        .rev()
        .find(|p| p.exists())
}

/// Write the provided settings (idempotent). Also used at start to repair a
/// crash between `state.json` and the settings file. Core keys are not
/// written (see `CORE_KEYS`); a value an older version wrote into them
/// (inside our folder) is removed.
pub fn apply_settings(
    c: &Component,
    dir: &Path,
    l: &Layout,
    settings: &SettingsStore,
) -> Result<Vec<String>, String> {
    let current = serde_json::to_value(settings.get()).unwrap_or(Value::Null);
    let mut patch = json!({});
    let mut kept = Vec::new();
    for p in &c.provides {
        let target = if p.path.is_empty() {
            dir.to_path_buf()
        } else {
            dir.join(&p.path)
        };
        let now = get_path(&current, &p.setting)
            .and_then(Value::as_str)
            .map(PathBuf::from);
        if CORE_KEYS.contains(&p.setting.as_str()) {
            match now {
                // A null in the patch removes the value (merge patch).
                Some(n) if l.owns(&n) => {
                    if let Some(o) = patch.as_object_mut() {
                        o.insert(p.setting.clone(), Value::Null);
                    }
                }
                Some(n) if n.exists() => kept.push(p.setting.clone()),
                _ => {}
            }
            continue;
        }
        match now {
            Some(n) if n == target => {}
            // The user's own path wins while it exists; a dead one is replaced.
            Some(n) if !l.owns(&n) && n.exists() => kept.push(p.setting.clone()),
            _ => crate::core::settings::merge_patch(
                &mut patch,
                &patch_for(&p.setting, Value::String(target.display().to_string())),
            ),
        }
    }
    if patch.as_object().is_some_and(|o| !o.is_empty()) {
        settings.update(&patch, |s| s.check_modules())?;
    }
    Ok(kept)
}

/// `.tfl-active` in the version that is now active (state rebuild).
fn mark_active(l: &Layout, id: &str, version: &str) {
    let _ = std::fs::write(l.version_dir(id, version).join(ACTIVE), b"");
}

/// Delete versions other than the active and the previous one, and
/// leftovers of interrupted runs. A folder in use stays until next time.
pub fn cleanup(l: &Layout, id: &str, st: &State) {
    let Ok(entries) = std::fs::read_dir(l.root.join(id)) else {
        return;
    };
    let a = st.active.get(id);
    let keep: Vec<&str> = [
        a.map(|a| a.version.as_str()),
        a.and_then(|a| a.previous.as_deref()),
        st.pending.get(id).map(String::as_str),
    ]
    .into_iter()
    .flatten()
    .collect();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !keep.contains(&name.as_str()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Go back to the kept previous version of `id`.
/// Forget a component and delete its folder (all versions) inside components.
pub fn remove(l: &Layout, id: &str) -> Result<(), String> {
    if !super::manifest::safe_name(id) {
        return Err("bad id".into());
    }
    l.edit(|st| {
        st.active.remove(id);
        st.pending.remove(id);
        st.failed.remove(id);
    })?;
    std::fs::remove_dir_all(l.root.join(id)).map_err(|e| e.to_string())
}

pub fn rollback(c: &Component, l: &Layout, settings: &SettingsStore) -> Result<String, String> {
    let _g = l.guard();
    let mut st = l.load();
    let a = st.active.get(&c.id).cloned().ok_or("not installed")?;
    let prev = a.previous.clone().ok_or("no previous version kept")?;
    let dir = l
        .checked_dir(&c.id, &prev)
        .ok_or_else(|| format!("previous version {prev} is gone"))?;
    st.active.insert(
        c.id.clone(),
        Active {
            version: prev.clone(),
            previous: Some(a.version),
        },
    );
    l.save(&st)?;
    let mut c2 = c.clone();
    c2.version = prev.clone();
    apply_settings(&c2, &dir, l, settings)?;
    mark_active(l, &c.id, &prev);
    Ok(prev)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::updater::fetch::tests::{serve, sha, tmp};
    use crate::modules::updater::manifest::tests::component;
    use crate::modules::updater::manifest::{FileRef, Provide};
    use std::io::Write;

    fn zip_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (n, b) in files {
                w.start_file(*n, o).unwrap();
                w.write_all(b).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    fn zip_component(id: &str, version: &str, url: &str, bytes: &[u8]) -> Component {
        let mut c = component(id, version, url, bytes.len() as u64, &sha(bytes));
        c.files[0].unpack = "zip".into();
        c.files[0].name = None;
        c.provides = vec![Provide {
            setting: "engine_dir".into(),
            path: String::new(),
        }];
        c
    }

    fn store() -> SettingsStore {
        SettingsStore::in_memory(Settings::default())
    }

    #[test]
    fn edits_from_many_threads_lose_nothing() {
        let d = tmp("edit-threads");
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let d = d.clone();
                std::thread::spawn(move || {
                    for i in 0..20 {
                        let l = Layout::new(&d);
                        l.edit(|s| s.pending.insert(format!("c{t}-{i}"), "1".into()))
                            .unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(Layout::new(&d).load().pending.len(), 160);
    }

    #[test]
    fn install_activate_update_and_keep_one_previous() {
        let data = tmp("flow");
        let l = Layout::new(&data);
        let s = store();
        let no = AtomicBool::new(false);
        let mut seen = 0;
        for v in ["1.0", "1.1", "1.2"] {
            let z = zip_bytes(&[("whisper-server.exe", v.as_bytes()), ("ggml.dll", b"x")]);
            let srv = serve(z.clone(), None, true);
            let c = zip_component("eng", v, &srv.url, &z);
            let dir = prepare(&c, &l, &no, &mut |n, t| {
                assert!(n <= t);
                seen += 1;
            })
            .unwrap();
            test(&c, &dir, &s.get(), &data).unwrap();
            // the run marks the version pending before it switches it in
            let mut st = l.load();
            st.pending.insert("eng".into(), v.into());
            l.save(&st).unwrap();
            assert!(activate(&c, &l, &s, true).unwrap().is_empty());
            assert!(l.load().pending.is_empty(), "no longer pending once active");
            assert_eq!(
                provided(&[&c], &l.load(), &l, "engine_dir"),
                Some(dir.clone())
            );
            assert_eq!(s.get().engine_dir, None, "core keys are not written");
            assert_eq!(
                std::fs::read(dir.join("whisper-server.exe")).unwrap(),
                v.as_bytes()
            );
        }
        assert!(seen > 0, "progress reported");
        let st = l.load();
        assert_eq!(
            st.active["eng"],
            Active {
                version: "1.2".into(),
                previous: Some("1.1".into())
            }
        );
        assert!(
            !l.version_dir("eng", "1.0").exists(),
            "only one previous version kept"
        );
        assert!(
            !l.root.join("downloads").read_dir().unwrap().any(|_| true),
            "parts removed"
        );
        // rollback to the kept one
        let c = zip_component("eng", "1.2", "https://x", b"x");
        assert_eq!(rollback(&c, &l, &s).unwrap(), "1.1");
        assert!(provided(&[&c], &l.load(), &l, "engine_dir")
            .unwrap()
            .ends_with("1.1"));
    }

    #[test]
    fn broken_zip_never_becomes_a_version() {
        let data = tmp("brokenzip");
        let l = Layout::new(&data);
        let bad = b"PK\x03\x04 this is not a zip archive".to_vec();
        let srv = serve(bad.clone(), None, true);
        let c = zip_component("eng", "1.0", &srv.url, &bad);
        let e = prepare(&c, &l, &AtomicBool::new(false), &mut |_, _| {}).unwrap_err();
        assert!(e.contains("broken archive"), "{e}");
        assert!(!l.version_dir("eng", "1.0").exists());
        assert!(!l.root.join("eng").join("1.0.staging").exists());
        assert!(
            !l.part(&c.files[0].sha256).exists(),
            "a broken archive is fetched again"
        );
    }

    #[test]
    fn traversal_entries_are_refused() {
        let z = zip_bytes(&[("../evil.dll", b"x")]);
        let d = tmp("trav");
        std::fs::write(d.join("a.zip"), &z).unwrap();
        assert!(unzip(&d.join("a.zip"), &d.join("out"))
            .unwrap_err()
            .contains("unsafe"));
        assert!(!d.join("evil.dll").exists());
    }

    #[test]
    fn contents_must_match_the_manifest() {
        let data = tmp("contents");
        let l = Layout::new(&data);
        let z = zip_bytes(&[("whisper-server.exe", b"real")]);
        let srv = serve(z.clone(), None, true);
        let mut c = zip_component("eng", "1.0", &srv.url, &z);
        c.contents = vec![super::super::manifest::Content {
            name: "whisper-server.exe".into(),
            size: 4,
            sha256: sha(b"fake"),
        }];
        let e = prepare(&c, &l, &AtomicBool::new(false), &mut |_, _| {}).unwrap_err();
        assert!(e.contains("does not match"), "{e}");
        assert!(!l.version_dir("eng", "1.0").exists());
    }

    #[test]
    fn failed_selftest_rolls_back_to_the_active_version() {
        let data = tmp("rollback");
        let l = Layout::new(&data);
        let s = store();
        let z = zip_bytes(&[("whisper-server.exe", b"one")]);
        let srv = serve(z.clone(), None, true);
        let good = zip_component("eng", "1.0", &srv.url, &z);
        let dir = prepare(&good, &l, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        test(&good, &dir, &s.get(), &data).unwrap();
        activate(&good, &l, &s, true).unwrap();

        // 1.1 ships an engine that cannot start: its self-test fails.
        let z2 = zip_bytes(&[("whisper-server.exe", b"not a program")]);
        let srv2 = serve(z2.clone(), None, true);
        let mut bad = zip_component("eng", "1.1", &srv2.url, &z2);
        bad.selftest = SelfTest::WhisperServer {
            exe: "whisper-server.exe".into(),
            model_setting: "modules.x.model".into(),
        };
        let mut st = l.load();
        st.pending.insert("eng".into(), "1.1".into());
        l.save(&st).unwrap();
        let d2 = prepare(&bad, &l, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        // Point the test at a model that exists, so the start itself fails.
        s.update(
            &json!({"modules": {"x": {"model": data.join("components/state.json")}}}),
            |_| Ok(()),
        )
        .unwrap();
        let e = test(&bad, &d2, &s.get(), &data).unwrap_err();
        assert!(e.contains("previous version stays"), "{e}");
        assert!(!d2.exists(), "failed version deleted");
        assert_eq!(l.load().active["eng"].version, "1.0");
        assert!(provided(&[&good], &l.load(), &l, "engine_dir")
            .unwrap()
            .ends_with("1.0"));
    }

    #[test]
    fn manual_paths_are_not_overwritten() {
        let data = tmp("manual");
        let l = Layout::new(&data);
        let s = store();
        let mine = data.join("my engine");
        std::fs::create_dir_all(&mine).unwrap();
        s.update(&json!({"engine_dir": mine}), |_| Ok(())).unwrap();
        let c = zip_component("eng", "1.0", "https://x", b"x");
        let kept = apply_settings(&c, &l.version_dir("eng", "1.0"), &l, &s).unwrap();
        assert_eq!(kept, vec!["engine_dir".to_string()]);
        assert_eq!(
            s.get().engine_dir.as_deref(),
            Some(mine.display().to_string().as_str())
        );
        // A path that no longer exists is left alone: the core skips it
        // and takes the installed component (engine::resolve_paths_with).
        s.update(&json!({"engine_dir": "Z:\\gone"}), |_| Ok(()))
            .unwrap();
        assert!(apply_settings(&c, &l.version_dir("eng", "1.0"), &l, &s)
            .unwrap()
            .is_empty());
        assert_eq!(s.get().engine_dir.as_deref(), Some("Z:\\gone"));
        // A value an older version wrote into our folder is removed.
        let ours = l.version_dir("eng", "0.9").display().to_string();
        s.update(&json!({"engine_dir": ours}), |_| Ok(())).unwrap();
        apply_settings(&c, &l.version_dir("eng", "1.0"), &l, &s).unwrap();
        assert_eq!(s.get().engine_dir, None);
    }

    /// A tampered state.json must not hand the core a folder outside the
    /// components folder (its whisper-server.exe would run unchecked).
    #[test]
    fn state_cannot_point_outside_the_components_folder() {
        let data = tmp("escape");
        let l = Layout::new(&data);
        let outside = data.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("whisper-server.exe"), b"evil").unwrap();
        std::fs::write(outside.join(".tfl-tested"), b"ok").unwrap();
        std::fs::create_dir_all(l.root.join("eng")).unwrap();
        let state = r#"{"active": {"eng": {"version": "../../outside"}}}"#;
        std::fs::write(l.root.join("state.json"), state).unwrap();
        let c = zip_component("eng", "1.0", "https://x", b"x");
        assert_eq!(provided(&[&c], &l.load(), &l, "engine_dir"), None);
        assert!(
            l.root.join("state.json.bad").is_file(),
            "tampered state quarantined"
        );
        // A real version without a passed self-test is not handed out either.
        let untested = l.version_dir("eng", "1.0");
        std::fs::create_dir_all(&untested).unwrap();
        l.save(&State {
            active: [(
                "eng".to_string(),
                Active {
                    version: "1.0".into(),
                    previous: None,
                },
            )]
            .into(),
            ..State::default()
        })
        .unwrap();
        assert_eq!(provided(&[&c], &l.load(), &l, "engine_dir"), None);
        std::fs::write(untested.join(".tfl-tested"), b"ok").unwrap();
        assert_eq!(provided(&[&c], &l.load(), &l, "engine_dir"), Some(untested));
    }

    /// A settings write that fails during activation must leave the old
    /// version active and the new one pending, not half switched.
    #[test]
    fn failed_settings_write_keeps_the_old_version() {
        let data = tmp("halfswitch");
        let l = Layout::new(&data);
        let s = store();
        let make = |v: &str| {
            let z = zip_bytes(&[("llama-server.exe", v.as_bytes())]);
            let srv = serve(z.clone(), None, true);
            let mut c = zip_component("llama", v, &srv.url, &z);
            c.provides = vec![Provide {
                setting: "modules.x.server_dir".into(),
                path: String::new(),
            }];
            (c, srv)
        };
        let (c1, _s1) = make("1.0");
        let d1 = prepare(&c1, &l, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        test(&c1, &d1, &s.get(), &data).unwrap();
        activate(&c1, &l, &s, true).unwrap();

        let (c2, _s2) = make("1.1");
        let d2 = prepare(&c2, &l, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        test(&c2, &d2, &s.get(), &data).unwrap();
        let mut st = l.load();
        st.pending.insert("llama".into(), "1.1".into());
        l.save(&st).unwrap();
        // A settings store whose file cannot be written.
        std::fs::write(data.join("blocker"), b"x").unwrap();
        let broken = SettingsStore::load(data.join("blocker").join("settings.json"));
        broken
            .update(&json!({"modules": {"x": {"server_dir": d1}}}), |_| Ok(()))
            .unwrap_err();
        assert!(activate(&c2, &l, &broken, true).is_err());
        let st = l.load();
        assert_eq!(
            st.active["llama"].version, "1.0",
            "old version stays active"
        );
        assert_eq!(
            st.pending.get("llama").map(String::as_str),
            Some("1.1"),
            "still pending"
        );
        assert!(d1.is_dir() && d2.is_dir());
        // Settings written, state.json not: the settings go back to 1.0.
        std::fs::create_dir_all(l.root.join("state.json.tmp")).unwrap();
        assert!(activate(&c2, &l, &s, true).is_err());
        assert_eq!(l.load().active["llama"].version, "1.0");
        let dir = get_path(
            &serde_json::to_value(s.get()).unwrap(),
            "modules.x.server_dir",
        )
        .and_then(Value::as_str)
        .map(PathBuf::from);
        assert_eq!(dir, Some(d1));
    }

    #[test]
    fn nested_settings_paths() {
        let p = patch_for("modules.refinement.server_dir", json!("C:\\x"));
        assert_eq!(
            p,
            json!({"modules": {"refinement": {"server_dir": "C:\\x"}}})
        );
        assert_eq!(
            get_path(&p, "modules.refinement.server_dir"),
            Some(&json!("C:\\x"))
        );
        assert_eq!(get_path(&p, "modules.nope"), None);
    }

    #[test]
    fn copy_files_keep_their_name() {
        let data = tmp("copy");
        let l = Layout::new(&data);
        let body = b"model bytes".to_vec();
        let srv = serve(body.clone(), None, true);
        let mut c = component("m", "1", &srv.url, body.len() as u64, &sha(&body));
        c.files = vec![FileRef {
            name: Some("ggml.bin".into()),
            ..c.files[0].clone()
        }];
        let dir = prepare(&c, &l, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(std::fs::read(dir.join("ggml.bin")).unwrap(), body);
    }
}
