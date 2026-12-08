//! Folders, the state file, unpacking, self-tests and activation.
//!
//! ```text
//! <data>\components\state.json              which version of each component is active (always here)
//! <models>\downloads\<sha>.part              downloads (resumable)
//! <models>\<kind>\<id>\<version>.staging    unpacking; deleted when found later
//! <models>\<kind>\<id>\<version>\           unpacked and verified (the rename is the commit)
//! <models>\<kind>\<id>\<version>\.tfl-tested   self-test passed
//! <models>\<kind>\<id>\<version>\.tfl-active   last activated here
//! ```
//!
//! `<models>` is the folder the user chose (`modules.updater.models_dir`), by default `<data>\components`. `<kind>` is
//! `speech-engine`, `speech-models`, `refinement-runtime` or `refinement-models`. Versions an older app put at
//! `<data>\components\<id>\<version>` stay valid while the default folder is in use. A component the probe found in a
//! folder of the user's is used in place (`State::found`); nothing in such a folder is ever written or deleted.
//!
//! A `state.json` that cannot be read goes to `state.json.bad`; the state is
//! rebuilt from the markers and nothing is deleted in that run. A version
//! becomes active only after its self-test passed: activation writes the
//! settings it provides, then `state.json` (tmp + rename) as the commit; until
//! then it stays pending. A failed self-test deletes the new folder and leaves
//! the active one. Models keep only the active version; the engine and the
//! runtime leave other tested versions on disk untouched (no UI lists or deletes them any more).

use super::fetch;
use super::manifest::{safe_name, Component, SelfTest};
use crate::core::settings::{Settings, SettingsStore};
use crate::core::{child, engine, platform};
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
pub(super) static STATE_LOCK: Mutex<()> = Mutex::new(());

const TESTED: &str = ".tfl-tested";
const ACTIVE: &str = ".tfl-active";
/// Unpacked size cap per archive (zip bomb guard): the biggest pack is 0.1 GB.
const MAX_UNPACKED: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Active {
    pub version: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub active: BTreeMap<String, Active>,
    /// Unpacked versions waiting for an idle moment (id -> version).
    pub pending: BTreeMap<String, String>,
    pub last_check_ms: u64,
    /// Versions whose self-test failed (id -> version): not fetched again
    /// automatically, only when the user asks or the manifest moves on.
    pub failed: BTreeMap<String, String>,
    /// The model the user picked per setting (setting -> id); none: the default. Older files also hold a version
    /// picked by hand per engine or runtime (id -> version): it is read and ignored, the manifest's build wins.
    pub chosen: BTreeMap<String, String>,
    /// Components the probe found in a folder of the user's, used in place: id -> the file (a model) or the folder
    /// (an engine or runtime). Each also has an `active` entry.
    pub found: BTreeMap<String, String>,
}

impl State {
    /// Every id and version must be a plain folder name: a state file that
    /// names `..` or a path is treated as broken (quarantine, rebuild).
    fn check(&self) -> Result<(), String> {
        let mut names = self
            .active
            .iter()
            .flat_map(|(k, a)| [k, &a.version])
            .chain(
                self.pending
                    .iter()
                    .chain(&self.failed)
                    .chain(&self.chosen)
                    .flat_map(|(k, v)| [k, v]),
            )
            .chain(self.found.keys());
        names
            .find(|n| !safe_name(n))
            .map_or(Ok(()), |n| Err(format!("unsafe name {n:?}")))
    }
}

/// The readable entries of a folder; none when it cannot be read.
fn entries(dir: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
    std::fs::read_dir(dir).into_iter().flatten().flatten()
}

/// One folder per kind of component inside the models folder.
const KINDS: [&str; 5] = [
    "speech-engine",
    "speech-models",
    "refinement-runtime",
    "refinement-models",
    "other",
];

/// The folder of a component's kind. ponytail: by id prefix; a new kind of component needs its prefix here.
fn kind(id: &str) -> &'static str {
    match id {
        i if i.starts_with("whisper-model") => KINDS[1],
        i if i.starts_with("whisper") => KINDS[0],
        i if i.starts_with("refine-model") => KINDS[3],
        i if i.starts_with("llama") => KINDS[2],
        _ => KINDS[4],
    }
}

#[derive(Clone)]
pub struct Layout {
    /// The models folder: where downloads and new versions go.
    pub root: PathBuf,
    /// `<data>\components`: `state.json`, and the versions of apps before the per-kind layout.
    old: PathBuf,
}

/// The folder the user chose for the models (`modules.updater.models_dir`), if any.
pub fn models_dir(s: &Settings) -> Option<PathBuf> {
    let d = s
        .modules
        .get("updater")?
        .get("models_dir")?
        .as_str()?
        .trim();
    (!d.is_empty()).then(|| PathBuf::from(d))
}

impl Layout {
    pub fn new(data_dir: &Path) -> Self {
        let old = data_dir.join("components");
        Self {
            root: old.clone(),
            old,
        }
    }
    /// With the models folder of the settings.
    pub fn of(data_dir: &Path, s: &Settings) -> Self {
        let mut l = Self::new(data_dir);
        l.root = models_dir(s).unwrap_or_else(|| l.old.clone());
        l
    }
    /// The same with another models folder.
    pub fn at(&self, root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            ..self.clone()
        }
    }
    pub fn id_dir(&self, id: &str) -> PathBuf {
        self.root.join(kind(id)).join(id)
    }
    pub fn version_dir(&self, id: &str, version: &str) -> PathBuf {
        let old = self.old.join(id).join(version);
        // Versions of older apps stay where they are while the default folder is in use.
        if self.root == self.old && old.exists() {
            old
        } else {
            self.id_dir(id).join(version)
        }
    }
    pub fn part(&self, sha256: &str) -> PathBuf {
        self.root.join("downloads").join(format!("{sha256}.part"))
    }
    pub fn state_file(&self) -> PathBuf {
        self.old.join("state.json")
    }
    /// The folders whose children are component ids.
    fn id_parents(&self) -> Vec<PathBuf> {
        let mut v = vec![self.old.clone()];
        v.extend(KINDS.iter().map(|k| self.root.join(k)));
        v
    }
    /// Every folder a component may have versions in: the per-kind one, and the one of older apps.
    pub fn id_dirs(&self, id: &str) -> [PathBuf; 2] {
        [self.id_dir(id), self.old.join(id)]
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
        self.id_parents().iter().any(|p| {
            entries(p).any(|e| e.path().is_dir() && e.file_name() != "downloads" && !is_kind(&e))
        })
    }
    /// Active and previous version per component from the markers: the
    /// newest `.tfl-active`, else the highest tested version.
    fn rebuild(&self) -> (State, bool) {
        let mut st = State::default();
        for e in self.id_parents().iter().flat_map(|p| entries(p)) {
            let id = e.file_name().to_string_lossy().to_string();
            if id == "downloads" || !e.path().is_dir() || is_kind(&e) {
                continue;
            }
            let mut tested: Vec<(Option<std::time::SystemTime>, String)> = entries(&e.path())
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
            if let Some((_, version)) = tested.into_iter().next() {
                st.active.insert(id, Active { version });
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
        std::fs::create_dir_all(&self.old).map_err(|e| e.to_string())?;
        let tmp = self.state_file().with_extension("json.tmp");
        let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, self.state_file()).map_err(|e| e.to_string())
    }
    /// The active, unpacked folder of `id`, if any (see `checked_dir`).
    pub fn active_dir(&self, s: &State, id: &str) -> Option<PathBuf> {
        if let Some(f) = s.found.get(id) {
            return Some(PathBuf::from(f)).filter(|p| p.exists());
        }
        let a = s.active.get(id)?;
        self.checked_dir(id, &a.version)
    }
    /// A version folder that is really ours: plain names, inside the
    /// components folder after links are resolved, self-test passed.
    pub fn checked_dir(&self, id: &str, version: &str) -> Option<PathBuf> {
        if !safe_name(id) || !safe_name(version) {
            return None;
        }
        let dir = self.version_dir(id, version);
        let real = dir.canonicalize().ok()?;
        let ours = [&self.root, &self.old]
            .iter()
            .any(|r| r.canonicalize().is_ok_and(|r| real.starts_with(r)));
        (ours && real.join(TESTED).is_file()).then_some(dir)
    }
    /// Is `p` in a folder this app made (not just a folder the user chose for the models)?
    pub fn owns(&self, p: &Path) -> bool {
        p.starts_with(&self.old) || KINDS.iter().any(|k| p.starts_with(self.root.join(k)))
    }
}

fn is_kind(e: &std::fs::DirEntry) -> bool {
    KINDS.contains(&e.file_name().to_string_lossy().as_ref())
}

/// The state without `id`, so the next run fetches it again. A folder of ours goes, a file or folder the user showed us
/// never does.
pub fn discard(l: &Layout, id: &str) -> Result<(), String> {
    let _g = l.guard();
    let mut st = l.load();
    match (st.found.remove(id), st.active.remove(id)) {
        (Some(p), _) => log::info!("updater: {id}: {p} is not used any more (left in place)"),
        (None, Some(a)) => {
            let dir = l.version_dir(id, &a.version);
            if dir.exists() && inside_any(l, &dir) && std::fs::remove_dir_all(&dir).is_ok() {
                log::info!("updater: {id}: removed {}", dir.display());
            }
        }
        _ => {}
    }
    st.pending.remove(id);
    l.save(&st)
}

fn inside_any(l: &Layout, p: &Path) -> bool {
    [&l.root, &l.old].iter().any(|r| inside(r, p))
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
    let total = c.size();
    let mut before = 0;
    for f in &c.files {
        let part = l.part(&f.sha256);
        fetch::download(f, &part, cancel, &mut |n| on(before + n, total))?;
        log::info!(
            "updater: {}: downloaded {} -> {} ({} bytes, sha256 ok)",
            c.id,
            f.url,
            part.display(),
            f.size
        );
        before += f.size;
    }
    let staging = l.id_dir(&c.id).join(format!("{}.staging", c.version));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let result = unpack_all(c, l, &staging).and_then(|()| verify(c, &staging, cancel, false));
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    std::fs::rename(&staging, &dir).map_err(|e| format!("cannot finish {}: {e}", c.id))?;
    log::info!("updater: {}: unpacked into {}", c.id, dir.display());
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
            ("copy", Some(name)) => {
                std::fs::rename(&part, staging.join(name))
                    .map_err(|e| format!("cannot move {name}: {e}"))?;
                log::info!(
                    "updater: {}: moved {} -> {}",
                    c.id,
                    part.display(),
                    staging.join(name).display()
                );
            }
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

/// Every file of the component against the manifest: size, then sha256. `dir` may be the file itself (a model found in
/// place). `models`: the copied model files too (a download checked them already).
pub fn verify(c: &Component, dir: &Path, cancel: &AtomicBool, models: bool) -> Result<(), String> {
    let copies = c
        .files
        .iter()
        .filter(|_| models)
        .filter_map(|f| Some((f.name.as_ref()?, f.size, &f.sha256)));
    let packed = c.contents.iter().map(|x| (&x.name, x.size, &x.sha256));
    for (name, size, sha) in packed.chain(copies) {
        let p = if dir.is_file() {
            dir.to_path_buf()
        } else {
            dir.join(name)
        };
        let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        if len != size || fetch::sha256_file(&p, cancel)? != *sha {
            return Err(format!("{} does not match the manifest", p.display()));
        }
    }
    Ok(())
}

/// The self-test of a new version: marks the folder on success, deletes it on failure (the active version stays:
/// rollback). Already marked: nothing to do.
pub fn test(
    c: &Component,
    dir: &Path,
    model: &dyn Fn(&str) -> Option<PathBuf>,
    log_dir: &Path,
) -> Result<(), String> {
    if dir.join(TESTED).is_file() {
        return Ok(());
    }
    match run_test(c, dir, model, log_dir) {
        Ok(()) => std::fs::write(dir.join(TESTED), b"ok").map_err(|e| e.to_string()),
        Err(e) => {
            let _ = std::fs::remove_dir_all(dir);
            Err(e)
        }
    }
}

/// Run the component's self-test in `dir`, whatever the folder is (a folder of the user's too: nothing is written).
pub fn run_test(
    c: &Component,
    dir: &Path,
    model: &dyn Fn(&str) -> Option<PathBuf>,
    log_dir: &Path,
) -> Result<(), String> {
    let t = Instant::now();
    let r =
        match &c.selftest {
            SelfTest::File => Ok(()),
            SelfTest::WhisperServer { exe, model_setting } => model_for(model, model_setting)
                .and_then(|m| whisper_test(&dir.join(exe), &m, log_dir)),
            SelfTest::LlamaServer { exe, model_setting } => model_for(model, model_setting)
                .and_then(|m| llama_test(&dir.join(exe), &m, log_dir)),
        };
    match r {
        Ok(()) => {
            log::info!(
                "updater: {} {} self-test ok in {} ms",
                c.id,
                c.version,
                t.elapsed().as_millis()
            );
            Ok(())
        }
        Err(e) => {
            log::warn!("updater: {} {} self-test failed: {e}", c.id, c.version);
            // A cause in plain words needs no wrapper around it.
            Err(if engine::is_plain(&e) {
                e
            } else {
                format!(
                    "{} {} failed its self-test, the version in use stays: {e}",
                    c.title, c.version
                )
            })
        }
    }
}

/// The model a component is tested with, from `model` (the caller's lookup
/// for the setting: the user's own file, else what is installed).
fn model_for(model: &dyn Fn(&str) -> Option<PathBuf>, setting: &str) -> Result<PathBuf, String> {
    model(setting)
        .filter(|m| m.is_file())
        .ok_or_else(|| format!("no model for the self-test ({setting} has no file)"))
}

/// A component whose self-test needs a model of a setting: that setting.
pub fn needs_model(c: &Component) -> Option<&str> {
    match &c.selftest {
        SelfTest::WhisperServer { model_setting, .. }
        | SelfTest::LlamaServer { model_setting, .. } => Some(model_setting),
        SelfTest::File => None,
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
    engine::pin_gpu(&mut cmd);
    let name = exe.display().to_string();
    Ok((Kid(child::spawn_logged(cmd, log, &name)?), port))
}

/// Poll `ok` every 200 ms while the child lives, at most `limit`. `of`: what it is (for the plain words of an exit
/// cause) and its exe.
fn wait_for(
    kid: &mut Kid,
    limit: Duration,
    log: &Path,
    of: (&str, &Path),
    ok: impl Fn() -> bool,
) -> Result<(), String> {
    let t = Instant::now();
    loop {
        if let Ok(Some(st)) = kid.0.try_wait() {
            let full = format!("exited during start ({st}): {}", child::log_tail(log));
            return Err(engine::start_failure(of.0, st, of.1.parent(), full));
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
    let token = platform::random_token()?;
    let (mut kid, port) = spawn(exe, &["--request-path", &format!("/{token}")], model, &log)?;
    let base = format!("http://127.0.0.1:{port}/{token}");
    let pid = kid.0.id();
    wait_for(
        &mut kid,
        Duration::from_secs(90),
        &log,
        ("speech engine", exe),
        || child::owns_port(pid, port) && engine::is_whisper_server(&base),
    )?;
    let wav = engine::encode_wav(&vec![0.0; 16_000]);
    engine::post_inference(&base, &wav, "en", None, 0.0, Duration::from_secs(60)).map(drop)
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
    let pid = kid.0.id();
    wait_for(
        &mut kid,
        Duration::from_secs(120),
        &log,
        ("refinement runtime", exe),
        || child::owns_port(pid, port) && child::health_ok(port),
    )
}

pub fn get_path<'a>(v: &'a Value, dotted: &str) -> Option<&'a Value> {
    dotted
        .split('.')
        .try_fold(v, |v, k| v.get(k))
        .filter(|v| !v.is_null())
}

/// The path the settings hold at the dotted `key`.
pub fn setting_path(s: &Settings, key: &str) -> Option<PathBuf> {
    let v = serde_json::to_value(s).unwrap_or(Value::Null);
    get_path(&v, key).and_then(Value::as_str).map(PathBuf::from)
}

pub fn patch_for(dotted: &str, value: Value) -> Value {
    dotted
        .rsplit('.')
        .fold(value, |inner, key| json!({ key: inner }))
}

/// Make `id` at `version` active: `state.json` is the commit point. Settings
/// are not written (paths are answered by `provided`); `write` false: install
/// only (a model that is downloaded but not picked touches nothing). Returns
/// the settings in which the user's own path was found (kept, not replaced).
pub fn activate(
    c: &Component,
    l: &Layout,
    settings: &SettingsStore,
    write: bool,
) -> Result<Vec<String>, String> {
    let _g = l.guard();
    let (mut st, rebuilt) = l.load_checked();
    st.active.insert(
        c.id.clone(),
        Active {
            version: c.version.clone(),
        },
    );
    st.pending.remove(&c.id);
    st.failed.remove(&c.id);
    st.found.remove(&c.id);
    // A leftover of an older version fails first: the new one stays pending.
    let kept = if write {
        apply_settings(c, l, settings)?
    } else {
        Vec::new()
    };
    l.save(&st)
        .map_err(|e| format!("cannot record {} {} as active: {e}", c.id, c.version))?;
    mark_active(l, &c.id, &c.version);
    if !rebuilt {
        cleanup(l, &c.id, &st, c.choice.is_none());
    }
    log::info!("updater: {} {} active", c.id, c.version);
    Ok(kept)
}

/// The path `key` gets from the active components in `comps`; a later
/// component wins. Only existing paths.
pub fn provided(comps: &[&Component], st: &State, l: &Layout, key: &str) -> Option<PathBuf> {
    comps
        .iter()
        .filter_map(|c| {
            let dir = l.active_dir(st, &c.id)?;
            let p = c.provides.iter().find(|p| p.setting == key)?;
            Some(if p.path.is_empty() || st.found.contains_key(&c.id) {
                dir
            } else {
                dir.join(&p.path)
            })
        })
        .rev()
        .find(|p| p.exists())
}

/// Nothing a component provides is written into the settings: the core and
/// the modules ask `Updater::resolve_path`, so the settings file holds only
/// what the user chose. A value an older version wrote into our folder is
/// removed; the settings where the user's own existing path stands are returned.
pub fn apply_settings(
    c: &Component,
    l: &Layout,
    settings: &SettingsStore,
) -> Result<Vec<String>, String> {
    let current = settings.get();
    let mut kept = Vec::new();
    for p in &c.provides {
        match setting_path(&current, &p.setting) {
            // A null in the patch removes the value (merge patch).
            Some(n) if l.owns(&n) => {
                settings.update(&patch_for(&p.setting, Value::Null), |s| s.check_modules())?;
            }
            Some(n) if n.exists() => kept.push(p.setting.clone()),
            _ => {}
        }
    }
    Ok(kept)
}

/// `.tfl-active` in the version that is now active (state rebuild).
fn mark_active(l: &Layout, id: &str, version: &str) {
    let _ = std::fs::write(l.version_dir(id, version).join(ACTIVE), b"");
}

/// Is `p` inside the components folder after links are resolved?
fn inside(root: &Path, p: &Path) -> bool {
    matches!((p.canonicalize(), root.canonicalize()), (Ok(p), Ok(r)) if p.starts_with(&r))
}

/// Delete versions other than the active one (`keep_tested`: other tested versions stay too) and leftovers of
/// interrupted runs. Engine and runtime keep theirs: nothing of the user's is deleted. A folder in use stays until next time. A link (junction) that leads out of the components
/// folder is left alone.
pub fn cleanup(l: &Layout, id: &str, st: &State, keep_tested: bool) {
    let a = st.active.get(id);
    let keep: Vec<&str> = [
        a.map(|a| a.version.as_str()),
        st.pending.get(id).map(String::as_str),
    ]
    .into_iter()
    .flatten()
    .collect();
    for dir in l.id_dirs(id).iter().filter(|d| inside_any(l, d)) {
        for e in entries(dir) {
            let name = e.file_name().to_string_lossy().to_string();
            let tested = keep_tested && l.checked_dir(id, &name).is_some();
            if !keep.contains(&name.as_str())
                && !tested
                && inside_any(l, &e.path())
                && std::fs::remove_dir_all(e.path()).is_ok()
            {
                log::info!("updater: {id}: removed {}", e.path().display());
            }
        }
    }
}

/// Download parts that no component waits for: a cancelled download of
/// something that is no longer wanted would otherwise stay for good.
pub fn drop_parts(l: &Layout, claimed: &[String]) {
    for e in entries(&l.root.join("downloads")) {
        let p = e.path();
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        if p.extension().is_some_and(|x| x == "part")
            && !claimed.iter().any(|c| c == stem)
            && std::fs::remove_file(&p).is_ok()
        {
            log::info!(
                "updater: removed {} (a download nobody waits for)",
                p.display()
            );
        }
    }
}

/// Delete a component's folder (all versions) and forget it. Under the state
/// guard, so a pick cannot slip in between the check `in_use` and the delete:
/// the files go first, and only when they are gone the state forgets them.
pub fn remove(
    l: &Layout,
    c: &Component,
    in_use: impl FnOnce(&State) -> bool,
) -> Result<(), String> {
    let id = &c.id;
    if !safe_name(id) {
        return Err("bad id".into());
    }
    let _g = l.guard();
    let mut st = l.load();
    if in_use(&st) {
        return Err("This model cannot be deleted now.".into());
    }
    for dir in l
        .id_dirs(id)
        .iter()
        .filter(|d| d.exists() && inside_any(l, d))
    {
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        log::info!("updater: {id}: removed {}", dir.display());
    }
    for f in &c.files {
        let _ = std::fs::remove_file(l.part(&f.sha256));
    }
    if let Some(p) = st.found.remove(id) {
        log::info!("updater: {id}: {p} is not used any more (left in place)");
    }
    st.active.remove(id);
    st.pending.remove(id);
    st.failed.remove(id);
    l.save(&st)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::core::settings::Settings;
    use crate::modules::updater::fetch::tests::{serve, sha, tmp};
    use crate::modules::updater::manifest::tests::component;
    use crate::modules::updater::manifest::{FileRef, Provide};
    use std::io::Write;

    /// The components' self-tests with the real servers: request path and
    /// port-owner check against whisper-server and llama-server (build PC).
    #[test]
    #[ignore = "needs the engine pack, the refinement runtime and models in spikes/; run by hand"]
    fn real_self_tests_pass_with_the_request_path_and_owner_check() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../spikes");
        let logs = std::env::temp_dir().join(format!("tfl-selftest-{}", std::process::id()));
        std::fs::create_dir_all(&logs).unwrap();
        let tiny = Path::new(r"D:\GIT\whisper.cpp\models\ggml-tiny.bin");
        whisper_test(&root.join("rt195/vulkan/whisper-server.exe"), tiny, &logs).unwrap();
        let qwen = root.join("llama/models/Qwen3.5-4B-Q4_K_M.gguf");
        llama_test(&root.join("llama/server/llama-server.exe"), &qwen, &logs).unwrap();
        let _ = std::fs::remove_dir_all(logs);
    }

    /// A self-test child that ends at once with "library not found" is named in plain words, the raw status goes to
    /// the log; the plain sentence is not wrapped again.
    #[test]
    fn a_self_test_that_cannot_load_a_library_says_so() {
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "exit", "3221225781"]); // 0xC0000135
        platform::hide_console(&mut cmd);
        let mut kid = Kid(cmd.spawn().unwrap());
        let log = std::env::temp_dir().join("tfl-selftest-dll.log");
        let exe = Path::new(r"C:\x\whisper-server.exe");
        let e = wait_for(
            &mut kid,
            Duration::from_secs(10),
            &log,
            ("speech engine", exe),
            || false,
        )
        .unwrap_err();
        assert!(engine::is_plain(&e), "{e}");
        assert!(!e.contains("exited during start"), "{e}");
    }

    pub fn zip_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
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

    /// The tested versions of `id` on this PC.
    pub(crate) fn versions(l: &Layout, id: &str) -> Vec<String> {
        let mut v: Vec<String> = entries(&l.id_dir(id))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|v| l.checked_dir(id, v).is_some())
            .collect();
        v.sort();
        v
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
    fn install_activate_update_and_keep_the_tested_versions() {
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
            test(&c, &dir, &|_| None, &data).unwrap();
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
                version: "1.2".into()
            }
        );
        assert_eq!(
            versions(&l, "eng").len(),
            3,
            "an engine keeps its tested versions"
        );
        std::fs::create_dir_all(l.id_dir("eng").join("0.9.staging")).unwrap();
        cleanup(&l, "eng", &st, true);
        assert_eq!(versions(&l, "eng").len(), 3);
        assert!(
            !l.id_dir("eng").join("0.9.staging").exists(),
            "leftovers go"
        );
        cleanup(&l, "eng", &st, false);
        assert_eq!(
            versions(&l, "eng"),
            ["1.2"],
            "a model keeps only the active one"
        );
        assert!(
            !l.root.join("downloads").read_dir().unwrap().any(|_| true),
            "parts removed"
        );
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
        assert!(!l.id_dir("eng").join("1.0.staging").exists());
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
        test(&good, &dir, &|_| None, &data).unwrap();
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
        let model = data.join("components/state.json");
        let e = test(&bad, &d2, &|_| Some(model.clone()), &data).unwrap_err();
        assert!(e.contains("version in use stays"), "{e}");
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
        let kept = apply_settings(&c, &l, &s).unwrap();
        assert_eq!(kept, vec!["engine_dir".to_string()]);
        assert_eq!(
            s.get().engine_dir.as_deref(),
            Some(mine.display().to_string().as_str())
        );
        // A path that no longer exists is left alone: the core skips it
        // and takes the installed component (engine::resolve_paths_with).
        s.update(&json!({"engine_dir": "Z:\\gone"}), |_| Ok(()))
            .unwrap();
        assert!(apply_settings(&c, &l, &s).unwrap().is_empty());
        assert_eq!(s.get().engine_dir.as_deref(), Some("Z:\\gone"));
        // A value an older version wrote into our folder is removed.
        let ours = l.version_dir("eng", "0.9").display().to_string();
        s.update(&json!({"engine_dir": ours}), |_| Ok(())).unwrap();
        apply_settings(&c, &l, &s).unwrap();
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
        std::fs::create_dir_all(l.id_dir("eng")).unwrap();
        let state = r#"{"active": {"eng": {"version": "../../outside"}}}"#;
        std::fs::write(l.state_file(), state).unwrap();
        let c = zip_component("eng", "1.0", "https://x", b"x");
        assert_eq!(provided(&[&c], &l.load(), &l, "engine_dir"), None);
        assert!(
            l.state_file().with_extension("json.bad").is_file(),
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

    /// A state.json that cannot be written must leave the old version active
    /// and the new one pending, not half switched.
    #[test]
    fn failed_state_write_keeps_the_old_version() {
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
        test(&c1, &d1, &|_| None, &data).unwrap();
        activate(&c1, &l, &s, true).unwrap();

        let (c2, _s2) = make("1.1");
        let d2 = prepare(&c2, &l, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        test(&c2, &d2, &|_| None, &data).unwrap();
        let mut st = l.load();
        st.pending.insert("llama".into(), "1.1".into());
        l.save(&st).unwrap();
        std::fs::create_dir_all(l.root.join("state.json.tmp")).unwrap();
        assert!(activate(&c2, &l, &s, true).is_err());
        let st = l.load();
        assert_eq!(st.active["llama"].version, "1.0", "old version stays");
        assert_eq!(st.pending.get("llama").map(String::as_str), Some("1.1"));
        assert!(d1.is_dir() && d2.is_dir());
        assert!(
            s.get().modules.is_empty(),
            "nothing is written into the settings"
        );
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
