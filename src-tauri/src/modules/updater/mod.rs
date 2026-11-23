//! Components: speech engine, models and the refinement runtime, installed
//! and kept current from `components/manifest.json` (docs/TECH-CHECK.md T11).
//! Default ON: without it a fresh machine has no way to the engine. Off,
//! or removed from the build, the manual paths in settings still work.
//!
//! No timer at idle: one check at app start; later checks only when the last
//! one is a day old, decided on an event that happens anyway (a dictation
//! ending, the engine stopping, a settings change). Switching on a module that
//! needs components (refinement) installs them. The first install of the speech
//! engine and model waits for the click on "Download" (setup card, 1.6 GB).
//! Downloaded versions are switched in only while the pipeline is idle and the
//! engine is stopped: on the engine's stop event, or at once when the user asked
//! (then the idle engine is stopped first).
//!
//! `module_call` methods: `status`, `check`, `setup` (the setup card's
//! Download: the missing speech engine and model), `install` (the Updates
//! Download: what is over 200 MB and not setup), `cancel`, `opt_in {id, on}`,
//! `rollback {id}`; the model picker (docs/ARCHITECTURE.md):
//! `download {id}`, `use {id}`, `reveal {id}`, `source {id}`.
//!
//! Developer hooks (only with the `dev-paths` feature, never in the installer
//! build): `TFL_MANIFEST` (path or URL of a dev manifest, may use `file://` and
//! http to 127.0.0.1), `TFL_UPDATER_AUTO=1` (installs what setup needs, as if
//! Download was clicked). A release build follows only the manifest inside the
//! exe, or a remote one over HTTPS with a valid minisign signature.

mod fetch;
mod gpu;
mod install;
mod manifest;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use crate::core::paths::normalize;
use crate::core::pipeline::PipelineState;
use crate::core::Lock;
use install::{Layout, State};
use manifest::{Component, Manifest, Source};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const NAME: &str = "updater";
const DAY_MS: u64 = 24 * 3600 * 1000;
/// Frontend channel for status and progress.
const EVENT: &str = "tfl:updater";
/// Manifest in the public releases repository (T9). `None` until it exists:
/// then the manifest built into the exe is the only source.
const MANIFEST_URL: Option<&str> = None;
/// A component bigger than this is never downloaded without the user's
/// click on Download, also not when a module that needs it is switched on.
const LARGE: u64 = 200 * 1024 * 1024;

/// What enabled modules (not this one) say they already have for a settings
/// key: `Module::resolve_path` through the registry. `None` in tests.
type Ask<'a> = &'a dyn Fn(&str) -> Option<std::path::PathBuf>;

#[derive(Clone, Debug, Default, Serialize)]
struct Live {
    /// `idle`, `checking`, `downloading`, `testing`.
    phase: &'static str,
    title: String,
    done: u64,
    total: u64,
    error: Option<String>,
    note: Option<String>,
}

#[derive(Default)]
struct Runtime {
    busy: AtomicBool,
    cancel: AtomicBool,
    last_check_ms: AtomicU64,
    has_pending: AtomicBool,
    live: Mutex<Live>,
    manifest: Mutex<Option<(Manifest, Source)>>,
    gpu: Mutex<Option<gpu::Gpu>>,
    last_emit: Mutex<Option<Instant>>,
}

fn rt() -> &'static Runtime {
    static R: OnceLock<Runtime> = OnceLock::new();
    R.get_or_init(Runtime::default)
}

use crate::core::unix_ms as now_ms;

fn embedded() -> Manifest {
    manifest::parse(manifest::EMBEDDED, Source::Embedded).expect("tested in manifest::tests")
}

/// The manifest to follow. `network`: also ask the releases repository.
/// Any failure falls back to the embedded one and says why.
fn load_manifest(st: &mut State, network: bool) -> (Manifest, Source, Option<String>) {
    let base = embedded();
    let (url, source) = match dev_env("TFL_MANIFEST") {
        Some(u) => (u, Source::Dev),
        // Remote only signed: without a public key there is no remote source.
        None => match (MANIFEST_URL, manifest::PUBLIC_KEY) {
            (Some(u), Some(_)) if network => (u.to_string(), Source::Remote),
            _ => return (base, Source::Embedded, None),
        },
    };
    let got = fetch::fetch_text(&url).and_then(|text| {
        if let (Some(key), Source::Remote) = (manifest::PUBLIC_KEY, source) {
            let sig = fetch::fetch_text(&format!("{url}.minisig"))?;
            manifest::verify_signature(key, text.as_bytes(), &sig)?;
        }
        let m = manifest::parse(&text, source)?;
        manifest::check_sequence(m.sequence, base.sequence, st.last_sequence)?;
        Ok(m)
    });
    match got {
        Ok(m) => {
            st.last_sequence = st.last_sequence.max(m.sequence);
            (m, source, None)
        }
        Err(e) => {
            log::warn!("updater: {e}; using the built-in manifest");
            (
                base,
                Source::Embedded,
                Some(format!("Manifest not loaded: {e}")),
            )
        }
    }
}

/// A developer override from the environment: only in `dev-paths` builds.
fn dev_env(name: &str) -> Option<String> {
    if !cfg!(feature = "dev-paths") {
        return None;
    }
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn current_manifest() -> (Manifest, Source) {
    rt().manifest.locked().clone().unwrap_or_else(|| {
        let (m, s, _) = load_manifest(&mut State::default(), false);
        (m, s)
    })
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Item {
    id: String,
    title: String,
    version: String,
    installed: Option<String>,
    /// `current`, `update`, `unsafe`, `missing`, `pending`, `failed`, `external`,
    /// `unavailable`, `blocked`, `off`.
    state: &'static str,
    reason: Option<String>,
    size: u64,
    when: String,
    /// `external` only: the file or folder that serves the component (an
    /// engine is shown by its folder), where "Open folder" goes, and the
    /// setting that holds it when the user set it (null: env, default).
    path: Option<String>,
    folder: Option<String>,
    set_by: Option<String>,
}

/// For a model choice: is `c` the one in use for its setting? The user's pick
/// (`state.chosen`), else the first of its group in the manifest.
fn chosen(m: &Manifest, st: &State, c: &Component) -> bool {
    let Some(key) = c.group() else { return true };
    let group = || m.components.iter().filter(|o| o.group() == Some(key));
    match st
        .chosen
        .get(key)
        .filter(|id| group().any(|o| &o.id == *id))
    {
        Some(id) => *id == c.id,
        None => group().next().is_some_and(|o| o.id == c.id),
    }
}

fn needed(m: &Manifest, c: &Component, st: &State, s: &crate::core::settings::Settings) -> bool {
    if !chosen(m, st, c) {
        return false;
    }
    match c.when.as_str() {
        "always" => true,
        "opt_in" => st.opt_in.contains(&c.id),
        w => w
            .strip_prefix("module:")
            .is_some_and(|m| s.module_enabled(m, false)),
    }
}

/// Where an outside path serves a component.
struct External {
    shown: std::path::PathBuf,
    set_by: Option<String>,
}

/// A path outside our folder already serves this component (manual
/// setting, env variable, the development default, or what the module that
/// uses it answers for its settings key).
fn external_path(
    c: &Component,
    l: &Layout,
    s: &crate::core::settings::Settings,
    ask: Ask,
) -> Option<External> {
    let mut core = crate::core::engine::resolve_paths(s);
    if dev_env("TFL_UPDATER_AUTO").is_some() {
        // Dev hook "behave like a fresh machine": the build PC's default
        // paths do not count, only env and the user's settings.
        let own = |env: &str, set: &Option<String>| {
            std::env::var(env)
                .ok()
                .or_else(|| set.clone())
                .map(std::path::PathBuf::from)
        };
        core.exe = own("TFL_ENGINE_DIR", &s.engine_dir)
            .unwrap_or_default()
            .join("whisper-server.exe");
        core.model = own("TFL_MODEL", &s.model_path).unwrap_or_default();
    }
    let v = serde_json::to_value(s).unwrap_or(Value::Null);
    let mut first = None;
    for p in &c.provides {
        let path = match p.setting.as_str() {
            "engine_dir" => Some(core.exe.clone()),
            "model_path" => Some(core.model.clone()),
            other => install::get_path(&v, other)
                .and_then(Value::as_str)
                .map(std::path::PathBuf::from)
                .filter(|p| p.exists())
                .or_else(|| ask(other)),
        }
        .filter(|p| p.exists() && !l.owns(p))?;
        // An engine is shown by its folder, not by its exe.
        let shown = normalize(&if p.setting == "engine_dir" {
            path.parent().map(std::path::Path::to_path_buf)?
        } else {
            path
        });
        if first.is_none() {
            // Set by the user: the setting itself names this path (not an env variable, not a default).
            let set = install::get_path(&v, &p.setting)
                .and_then(Value::as_str)
                .is_some_and(|t| normalize(std::path::Path::new(t.trim())) == shown);
            first = Some(External {
                shown,
                set_by: set.then(|| p.setting.clone()),
            });
        }
    }
    first
}

/// The folder of a model file the user put on this PC (the picker's "On this PC"), resolved here, never
/// taken from the UI. A model the app installed has none: it is deleted, not opened.
fn own_folder(
    c: &Component,
    l: &Layout,
    st: &State,
    s: &crate::core::settings::Settings,
    ask: Ask,
) -> Option<std::path::PathBuf> {
    l.active_dir(st, &c.id).is_none().then_some(())?;
    let p = external_path(c, l, s, ask)?.shown;
    if p.is_dir() {
        Some(p)
    } else {
        p.parent().map(std::path::Path::to_path_buf)
    }
}

/// Requirements with the compute capability read only when it can matter.
fn meets(c: &Component, g: &gpu::Gpu) -> Result<(), String> {
    let r = &c.requires;
    if r.min_compute_capability.is_none() {
        return gpu::meets(r, g);
    }
    let without = manifest::Requires {
        min_compute_capability: None,
        ..r.clone()
    };
    gpu::meets(&without, g)?;
    static CC: OnceLock<Option<(i32, i32)>> = OnceLock::new();
    let g2 = gpu::Gpu {
        compute_capability: *CC.get_or_init(gpu::compute_capability),
        ..g.clone()
    };
    gpu::meets(r, &g2)
}

fn plan(
    m: &Manifest,
    st: &State,
    l: &Layout,
    s: &crate::core::settings::Settings,
    g: &gpu::Gpu,
    ask: Ask,
) -> Vec<Item> {
    m.components
        .iter()
        .map(|c| {
            let installed = l
                .active_dir(st, &c.id)
                .map(|_| st.active[&c.id].version.clone());
            let need = needed(m, c, st, s);
            let mut reason = None;
            let mut own = None;
            let state = if !need {
                "off"
            } else if st.pending.get(&c.id) == Some(&c.version) {
                "pending"
            } else if let Err(r) = meets(c, g) {
                reason = Some(r);
                "blocked"
            } else if st.failed.get(&c.id) == Some(&c.version)
                && installed.as_ref() != Some(&c.version)
            {
                reason = Some(format!("{} failed its self-test", c.version));
                "failed"
            } else {
                match &installed {
                    Some(v) if *v == c.version => "current",
                    Some(v) if manifest::compare_versions(v, &c.min_safe_version).is_lt() => {
                        "unsafe"
                    }
                    Some(_) if c.available => "update",
                    Some(_) => "current",
                    None => match external_path(c, l, s, ask) {
                        Some(e) => {
                            own = Some(e);
                            "external"
                        }
                        None if !c.available => "unavailable",
                        None => "missing",
                    },
                }
            };
            Item {
                id: c.id.clone(),
                title: c.title.clone(),
                version: c.version.clone(),
                installed,
                state,
                reason,
                size: c.files.iter().map(|f| f.size).sum(),
                when: c.when.clone(),
                path: own.as_ref().map(|e| e.shown.display().to_string()),
                folder: own.as_ref().map(|e| {
                    let dir = if e.shown.is_dir() {
                        Some(e.shown.as_path())
                    } else {
                        e.shown.parent()
                    };
                    dir.unwrap_or(&e.shown).display().to_string()
                }),
                set_by: own.and_then(|e| e.set_by),
            }
        })
        .collect()
}

/// Which part of the plan a run takes.
#[derive(Clone, Copy, PartialEq)]
enum Take {
    /// Startup, daily or settings change, "Check now": updates and missing
    /// module components, nothing over `LARGE`.
    Auto,
    /// The setup card's click: the missing setup components, any size.
    Setup,
    /// The Updates click: everything over `LARGE` that is not setup.
    Consent,
}

/// What a run takes. `asked`: a version that failed its self-test is tried
/// again only when the user asked. The two click scopes are what the buttons
/// name: `status` sums the same lists, so no download over `LARGE` happens
/// without a click that names it.
fn picked(items: &[Item], take: Take, asked: bool) -> Vec<&Item> {
    items
        .iter()
        .filter(|i| match take {
            Take::Setup => i.when == "always" && i.state == "missing",
            Take::Consent => {
                i.size > LARGE
                    && matches!(i.state, "missing" | "update" | "unsafe")
                    && !(i.when == "always" && i.state == "missing")
            }
            Take::Auto => {
                i.size <= LARGE
                    && match i.state {
                        "update" | "unsafe" => true,
                        "failed" => asked,
                        "missing" => i.when != "always",
                        _ => false,
                    }
            }
        })
        .collect()
}

fn to_install(items: &[Item], take: Take, asked: bool) -> Vec<String> {
    picked(items, take, asked)
        .iter()
        .map(|i| i.id.clone())
        .collect()
}

fn gpu_now(refresh: bool) -> gpu::Gpu {
    let mut g = rt().gpu.locked();
    if refresh || g.is_none() {
        *g = Some(gpu::detect());
    }
    g.clone().unwrap_or_default()
}

fn set_live(ctx: &ModuleContext, f: impl FnOnce(&mut Live), force: bool) {
    f(&mut rt().live.locked());
    let mut last = rt().last_emit.locked();
    if force || last.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
        *last = Some(Instant::now());
        drop(last);
        if let Some(app) = &ctx.app {
            use tauri::Emitter;
            let _ = app.emit(EVENT, status(ctx));
        }
    }
}

/// Pipeline idle and the engine stopped. `interactive`: stop an idle engine.
fn swap_allowed(ctx: &ModuleContext, interactive: bool) -> bool {
    if ctx
        .pipeline()
        .is_some_and(|p| p.state() != PipelineState::Idle)
    {
        return false;
    }
    match ctx.engine() {
        Some(e) if e.is_running() => {
            if interactive && e.is_idle() {
                e.stop();
                true
            } else {
                false
            }
        }
        _ => true,
    }
}

#[derive(Clone, PartialEq)]
enum Job {
    /// "Download" on one entry of the model picker: that model only.
    Fetch(String),
    /// Startup, daily or settings change: updates and module components.
    Check,
    /// The user asked ("Check now"): the same, and an idle engine is stopped.
    CheckNow,
    /// "Download" on the setup card: the missing setup components, only those.
    Setup,
    /// "Download" in the Updates section: what is over 200 MB and not setup.
    Install,
    /// Only switch in what is pending.
    Activate,
}

fn spawn(ctx: &ModuleContext, job: Job) {
    if rt().busy.swap(true, Ordering::AcqRel) {
        return;
    }
    rt().cancel.store(false, Ordering::Relaxed);
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("updater".into())
        .spawn(move || {
            run(&ctx, job);
            rt().busy.store(false, Ordering::Release);
            set_live(&ctx, |l| l.phase = "idle", true);
        });
    if spawned.is_err() {
        rt().busy.store(false, Ordering::Release);
    }
}

fn run(ctx: &ModuleContext, job: Job) {
    let l = Layout::new(&ctx.data_dir);
    let mut st = l.load();
    if job != Job::Activate {
        set_live(
            ctx,
            |x| {
                *x = Live {
                    phase: "checking",
                    ..Live::default()
                };
            },
            true,
        );
        let (m, src, note) = load_manifest(&mut st, true);
        *rt().manifest.locked() = Some((m, src));
        st.last_check_ms = now_ms();
        rt().last_check_ms
            .store(st.last_check_ms, Ordering::Relaxed);
        record_check(&l, &st);
        st = l.load();
        set_live(ctx, |x| x.note = note, false);
    }
    let (m, _) = current_manifest();
    let items = plan(
        &m,
        &st,
        &l,
        &ctx.settings.get(),
        &gpu_now(job != Job::Activate),
        &|k| ctx.resolve_path(k),
    );
    let todo = match &job {
        Job::Activate => Vec::new(),
        Job::Fetch(id) => vec![id.clone()],
        Job::Setup => to_install(&items, Take::Setup, true),
        Job::Install => to_install(&items, Take::Consent, true),
        _ => to_install(&items, Take::Auto, job != Job::Check),
    };
    for c in m.components.iter().filter(|c| todo.contains(&c.id)) {
        set_live(
            ctx,
            |x| {
                x.phase = "downloading";
                x.title = c.title.clone();
                x.done = 0;
                x.total = c.files.iter().map(|f| f.size).sum();
            },
            true,
        );
        match install::prepare(c, &l, &rt().cancel, &mut |done, total| {
            set_live(ctx, |x| (x.done, x.total) = (done, total), false)
        }) {
            Ok(_) => {
                let _ = l.edit(|st| st.pending.insert(c.id.clone(), c.version.clone()));
                rt().has_pending.store(true, Ordering::Relaxed);
                log::info!("updater: {} {} downloaded and unpacked", c.id, c.version);
            }
            Err(e) => {
                log::warn!("updater: {}: {e}", c.id);
                set_live(ctx, |x| x.error = Some(format!("{}: {e}", c.title)), true);
                if rt().cancel.load(Ordering::Relaxed) {
                    return;
                }
            }
        }
    }
    activate_pending(ctx, &m, &l, job != Job::Check && job != Job::Activate);
    if job == Job::Setup || job == Job::Install || job == Job::CheckNow {
        log::info!("updater: done");
    }
}

/// What a check found (when, the newest manifest sequence) goes into the state
/// as a change of those two fields, not as the snapshot taken before the
/// network call: a model picked meanwhile stays picked.
fn record_check(l: &Layout, seen: &State) {
    let _ = l.edit(|s| {
        s.last_check_ms = seen.last_check_ms;
        s.last_sequence = s.last_sequence.max(seen.last_sequence);
    });
}

/// Test and switch in every pending version, in manifest order, each one
/// only while swapping is allowed.
fn activate_pending(ctx: &ModuleContext, m: &Manifest, l: &Layout, interactive: bool) {
    for c in &m.components {
        let st = l.load();
        if st.pending.get(&c.id) != Some(&c.version) {
            continue;
        }
        // A downloaded model nobody picked touches nothing that runs: no wait.
        let need = needed(m, c, &st, &ctx.settings.get());
        if need && !swap_allowed(ctx, interactive) {
            log::info!(
                "updater: {} {} waits until dictation is idle",
                c.id,
                c.version
            );
            return;
        }
        let dir = l.version_dir(&c.id, &c.version);
        let model = |key: &str| model_for_test(ctx, m, l, key);
        // No model yet is not a failure of this version: it stays pending
        // and is tested when a model arrives (a later run or download).
        if install::needs_model(c).is_some_and(|key| model(key).is_none()) {
            set_live(
                ctx,
                |x| x.note = Some(format!("{} waits for its model.", c.title)),
                true,
            );
            continue;
        }
        set_live(
            ctx,
            |x| {
                x.phase = "testing";
                x.title = c.title.clone();
            },
            true,
        );
        if let Err(e) = install::test(c, &dir, &model, &ctx.data_dir.join("logs")) {
            let _ = l.edit(|st| {
                st.pending.remove(&c.id);
                st.failed.insert(c.id.clone(), c.version.clone());
            });
            set_live(ctx, |x| x.error = Some(e), true);
            continue;
        }
        // A failed switch keeps the version pending: tried again when idle.
        match install::activate(c, l, &ctx.settings, need) {
            Ok(kept) if !kept.is_empty() => set_live(
                ctx,
                |x| {
                    x.note = Some(format!(
                        "{} installed; your own path for {} was kept.",
                        c.title,
                        kept.join(", ")
                    ))
                },
                true,
            ),
            Ok(_) => {}
            Err(e) => set_live(ctx, |x| x.error = Some(e), true),
        }
    }
    rt().has_pending
        .store(!l.load().pending.is_empty(), Ordering::Relaxed);
}

/// The model a self-test runs with for the setting `key`: the user's own file
/// (a dead path would fail the test), else an installed one (the picked one
/// first), else what the module or the core finds (env, dev default).
fn model_for_test(
    ctx: &ModuleContext,
    m: &Manifest,
    l: &Layout,
    key: &str,
) -> Option<std::path::PathBuf> {
    let s = ctx.settings.get();
    let own = install::get_path(&serde_json::to_value(&s).unwrap_or(Value::Null), key)
        .and_then(Value::as_str)
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file());
    let st = l.load();
    let comps: Vec<&Component> = m.components.iter().filter(|c| chosen(m, &st, c)).collect();
    own.or_else(|| install::provided(&comps, &st, l, key))
        .or_else(|| ctx.resolve_path(key))
        .or_else(|| {
            (key == "model_path")
                .then(|| crate::core::engine::resolve_paths(&s).model)
                .filter(|p| p.is_file())
        })
}

/// Bring settings in line with `state.json` (a crash between the two, an
/// opt-out) and remove leftovers of interrupted runs. When two active
/// components provide the same setting, the later one in the manifest wins
/// (CUDA after Vulkan).
fn reconcile(ctx: &ModuleContext) {
    let l = Layout::new(&ctx.data_dir);
    // Cleanup only on a state that was read as written, never on a rebuilt one.
    let (st, rebuilt) = l.load_checked();
    let (m, _) = current_manifest();
    let s = ctx.settings.get();
    let live: Vec<&Component> = m
        .components
        .iter()
        .filter(|c| needed(&m, c, &st, &s) && l.active_dir(&st, &c.id).is_some())
        .collect();
    for (i, c) in live.iter().enumerate() {
        let later = &live[i + 1..];
        let shadowed = c.provides.iter().all(|p| {
            later
                .iter()
                .any(|o| o.provides.iter().any(|q| q.setting == p.setting))
        });
        if shadowed && !c.provides.is_empty() {
            continue;
        }
        if let Err(e) = install::apply_settings(c, &l, &ctx.settings) {
            log::warn!("updater: {}: {e}", c.id);
        }
    }
    for c in m.components.iter().filter(|_| !rebuilt) {
        install::cleanup(&l, &c.id, &st);
    }
    // Parts of cancelled downloads that nothing wants any more. Not while a
    // run downloads (its part belongs to what it fetches).
    if !rebuilt && !rt().busy.load(Ordering::Relaxed) {
        let claimed: Vec<String> = m
            .components
            .iter()
            .filter(|c| {
                st.pending.contains_key(&c.id)
                    || (needed(&m, c, &st, &s) && l.active_dir(&st, &c.id).is_none())
            })
            .flat_map(|c| c.files.iter().map(|f| f.sha256.clone()))
            .collect();
        install::drop_parts(&l, &claimed);
    }
    rt().last_check_ms
        .store(st.last_check_ms, Ordering::Relaxed);
    rt().has_pending
        .store(!st.pending.is_empty(), Ordering::Relaxed);
}

fn status(ctx: &ModuleContext) -> Value {
    let l = Layout::new(&ctx.data_dir);
    let st = l.load();
    let s = ctx.settings.get();
    let (m, src) = current_manifest();
    let g = gpu_now(false);
    let items = plan(&m, &st, &l, &s, &g, &|k| ctx.resolve_path(k));
    let live = rt().live.locked().clone();
    let setup_needed = crate::core::engine::check_paths(&crate::core::engine::resolve_paths_with(
        &s,
        ctx.bus.stages(),
    ))
    .is_err();
    // Needed, not here, and only downloaded after a click (over 200 MB).
    let consent = picked(&items, Take::Consent, false);
    let consent_size: u64 = consent.iter().map(|i| i.size).sum();
    let setup: Vec<&Item> = items
        .iter()
        .filter(|i| i.when == "always" && !matches!(i.state, "current" | "external" | "off"))
        .collect();
    let setup_size: u64 = picked(&items, Take::Setup, false)
        .iter()
        .map(|i| i.size)
        .sum();
    // Shown only when the pack is published and card and driver fit.
    let cuda = m
        .components
        .iter()
        .find(|c| c.when == "opt_in" && c.available && meets(c, &g).is_ok());
    let line = match consent.first() {
        Some(i) if live.phase == "idle" && live.error.is_none() && !setup_needed => format!(
            "{} needs a download ({:.1} GB). Click Download to get it.",
            i.title,
            consent_size as f64 / 1e9
        ),
        _ => status_line(&live, setup_needed, &setup, &items),
    };
    json!({
        "line": line,
        "busy": rt().busy.load(Ordering::Relaxed),
        "live": live,
        "setup_needed": setup_needed,
        "setup_ready": setup_needed && !setup.is_empty() && setup.iter().all(|i| i.state == "missing" || i.state == "pending"),
        "setup_size": setup_size,
        "consent_size": consent_size,
        "models": models(&m, &st, &l, &s, &|k| ctx.resolve_path(k)),
        "components": items,
        "cuda_offer": cuda.map(|c| json!({
            "id": c.id, "title": c.title, "text": c.offer, "size": c.files.iter().map(|f| f.size).sum::<u64>(),
            "selected": st.opt_in.contains(&c.id),
        })),
        "manifest": { "source": format!("{src:?}").to_lowercase(), "sequence": m.sequence, "signed": manifest::PUBLIC_KEY.is_some() && src == Source::Remote },
        "trust": if manifest::PUBLIC_KEY.is_some() { "Downloads are checked by signature and checksum." } else { "Downloads are checked by checksum over HTTPS. The component list is not signed yet." },
        "last_check_ms": st.last_check_ms,
        "check_note": check_note(&m, src),
        "gpu": g,
    })
}

/// The model picker of the Engine section, one entry per choice. `here`:
/// installed by us, or (the default only) a file of the user's or the
/// development default serves it. `own`: the user's file in the setting
/// (Advanced), which wins over any choice.
fn models(
    m: &Manifest,
    st: &State,
    l: &Layout,
    s: &crate::core::settings::Settings,
    ask: Ask,
) -> Vec<Value> {
    let v = serde_json::to_value(s).unwrap_or(Value::Null);
    m.components
        .iter()
        .filter_map(|c| {
            let (key, pick) = (c.group()?, c.choice.as_ref()?);
            let first = m.components.iter().find(|o| o.group() == Some(key))?.id == c.id;
            let own = install::get_path(&v, key)
                .and_then(Value::as_str)
                .map(|p| std::path::Path::new(p.trim()))
                .filter(|p| p.is_file() && !l.owns(p))
                .map(|p| p.display().to_string());
            let installed = l.active_dir(st, &c.id).is_some();
            Some(json!({
                "id": c.id, "group": key, "name": pick.name, "note": pick.note, "title": c.title,
                "size": c.files.iter().map(|f| f.size).sum::<u64>(), "url": c.files[0].url,
                "page": source_page(&c.files[0].url), "when": c.when, "available": c.available, "default": first,
                "installed": installed, "here": installed || (first && external_path(c, l, s, ask).is_some()),
                "used": chosen(m, st, c), "own": own,
            }))
        })
        .collect()
}

/// The page that shows a download (size, checksum): a Hugging Face `resolve`
/// link becomes its `blob` page, so a click does not start a browser download.
fn source_page(url: &str) -> String {
    match url.strip_prefix("https://huggingface.co/") {
        Some(rest) => format!(
            "https://huggingface.co/{}",
            rest.replacen("/resolve/", "/blob/", 1)
        ),
        None => url.to_string(),
    }
}

/// "Use" in the model picker: remember the pick and fill the setting at once
/// (the user's own file stays, `apply_settings`). The default may always be
/// picked; another model only once it is installed. Nothing is downloaded.
/// It takes effect with the next dictation: an idle engine is stopped now,
/// and during a dictation nothing is saved (the live text and the final text
/// of one dictation must come from one model).
fn pick_model(ctx: &ModuleContext, id: &str) -> Result<(), String> {
    let l = Layout::new(&ctx.data_dir);
    let _g = l.guard();
    let mut st = l.load();
    let (m, _) = current_manifest();
    let c = m
        .components
        .iter()
        .find(|c| c.id == id && c.group().is_some())
        .ok_or("unknown model")?;
    let key = c.group().unwrap_or_default();
    let first = m
        .components
        .iter()
        .find(|o| o.group() == Some(key))
        .map(|o| o.id == id);
    let dir = l.active_dir(&st, id);
    if dir.is_none() && first != Some(true) {
        return Err(format!("{} is not downloaded yet.", c.title));
    }
    // The speech engine is stopped for a new speech model; a refinement model
    // needs no engine stop (its server follows the path), only no dictation.
    let ok = if key == "model_path" {
        swap_allowed(ctx, true)
    } else {
        ctx.pipeline()
            .is_none_or(|p| p.state() == PipelineState::Idle)
    };
    if !ok {
        return Err("Dictation is running; try again when it is done.".into());
    }
    st.chosen.insert(key.to_string(), id.to_string());
    l.save(&st)?;
    match dir {
        Some(_) => drop(install::apply_settings(c, &l, &ctx.settings)?),
        // The default from elsewhere: a value that points into our folder goes.
        None => {
            let v = serde_json::to_value(ctx.settings.get()).unwrap_or(Value::Null);
            let ours = install::get_path(&v, key).and_then(Value::as_str);
            if ours.is_some_and(|p| l.owns(std::path::Path::new(p))) {
                ctx.settings
                    .update(&install::patch_for(key, Value::Null), |s| s.check_modules())?;
            }
        }
    }
    // Windows that show the model in use (Engine facts) read it again.
    ctx.bus.publish(Event::SettingsChanged);
    Ok(())
}

/// Why "Check now" cannot find anything new yet: one sentence, not an error.
fn check_note(m: &Manifest, src: Source) -> Option<String> {
    let list = src == Source::Embedded && MANIFEST_URL.is_none();
    let unpublished = m
        .components
        .iter()
        .any(|c| c.when == "always" && !c.available);
    match (list, unpublished) {
        (true, true) => Some("Check now compares with the component list built into this app, and the speech engine pack is not published yet, so there is nothing new to find.".into()),
        (true, false) => Some("Check now compares with the component list built into this app; newer components come with a new version of the app.".into()),
        (false, true) => Some("The speech engine pack is not published yet, so there is nothing new to find.".into()),
        (false, false) => None,
    }
}

fn status_line(live: &Live, setup_needed: bool, setup: &[&Item], items: &[Item]) -> String {
    match live.phase {
        "checking" => return "Checking for updates.".into(),
        "downloading" if live.total > 0 => {
            return format!(
                "Downloading {}: {} %.",
                live.title,
                live.done * 100 / live.total
            )
        }
        "testing" => return format!("Testing {}.", live.title),
        _ => {}
    }
    if let Some(e) = &live.error {
        return format!("Error: {e}");
    }
    if setup_needed {
        if let Some(b) = setup.iter().find(|i| i.state == "blocked") {
            return format!("Setup needed: {}", b.reason.clone().unwrap_or_default());
        }
        if setup.iter().any(|i| i.state == "unavailable") {
            return "Setup needed: the speech engine is not published for download yet. Set its folder by hand.".into();
        }
        return "Setup needed: the speech engine and model are not installed.".into();
    }
    if let Some(i) = items.iter().find(|i| i.state == "pending") {
        return format!(
            "{} {} is ready and is switched in when dictation is idle.",
            i.title, i.version
        );
    }
    if let Some(i) = items
        .iter()
        .find(|i| matches!(i.state, "update" | "unsafe" | "missing"))
    {
        return format!("{} {} is waiting to download.", i.title, i.version);
    }
    if let Some(i) = items.iter().find(|i| i.state == "failed") {
        return format!(
            "{} {} failed its self-test; {} stays active. Check now tries again.",
            i.title,
            i.version,
            i.installed.as_deref().unwrap_or("the previous version")
        );
    }
    if let Some(i) = items.iter().find(|i| i.state == "blocked") {
        return format!("{}: {}", i.title, i.reason.clone().unwrap_or_default());
    }
    // Nothing is claimed that was not looked at: the list this app ships with is the only list there is
    // (check_note says so), and parts from the user's own folders are not ours to update.
    let wanted: Vec<&Item> = items.iter().filter(|i| i.state != "off").collect();
    let own = wanted.iter().filter(|i| i.state == "external").count();
    if wanted.is_empty() {
        "Nothing to update.".into()
    } else if own == wanted.len() {
        "Using your own folders. Nothing to update.".into()
    } else if own > 0 {
        "Installed parts are current. The rest uses your own folders.".into()
    } else {
        "Installed parts are current.".into()
    }
}

/// Which whisper.cpp the speech engine in use is. `None` when there is no engine exe.
fn whisper_version(ctx: &ModuleContext) -> Option<String> {
    let exe = crate::core::engine::resolve_paths_with(&ctx.settings.get(), ctx.bus.stages()).exe;
    if !exe.is_file() {
        return None;
    }
    let l = Layout::new(&ctx.data_dir);
    let st = l.load();
    let (m, _) = current_manifest();
    let engines: Vec<&Component> = m
        .components
        .iter()
        .filter(|c| c.provides.iter().any(|p| p.setting == "engine_dir"))
        .collect();
    // 1. A pack this updater installed: its version is the whisper.cpp version.
    for c in &engines {
        if let (Some(dir), Some(a)) = (l.active_dir(&st, &c.id), st.active.get(&c.id)) {
            if exe.parent() == Some(dir.as_path()) {
                return Some(a.version.clone());
            }
        }
    }
    // 2. The user's own folder: the version only when the exe is byte for byte one we know.
    let name = exe.file_name()?.to_str()?;
    let sum = fetch::sha256_file(&exe, &AtomicBool::new(false)).ok()?;
    if let Some(c) = engines
        .iter()
        .find(|c| c.contents.iter().any(|x| x.name == name && x.sha256 == sum))
    {
        return Some(format!("{} (tested build)", c.version));
    }
    // 3. Anything else may be any build: say what we tested with, not what it is.
    Some(match engines.first() {
        Some(c) => format!("unknown (tested with {})", c.version),
        None => "unknown".into(),
    })
}

pub struct Updater;

impl Module for Updater {
    fn name(&self) -> &'static str {
        NAME
    }

    fn default_enabled(&self) -> bool {
        true
    }

    fn init(&self, ctx: &ModuleContext) -> Result<(), String> {
        // Self-test and unit tests run without the app: no checks there.
        if ctx.app.is_none() {
            return Ok(());
        }
        reconcile(ctx);
        let auto = dev_env("TFL_UPDATER_AUTO").is_some();
        spawn(ctx, if auto { Job::Setup } else { Job::Check });
        Ok(())
    }

    fn on_event(&self, ctx: &ModuleContext, event: &Event) {
        if ctx.app.is_none() {
            return;
        }
        let quiet = match event {
            Event::Engine { running: false } => true,
            Event::StateChanged { state } => *state == PipelineState::Idle,
            Event::SettingsChanged => {
                // A module that needs components was switched on.
                let l = Layout::new(&ctx.data_dir);
                let st = l.load();
                let s = ctx.settings.get();
                let (m, _) = current_manifest();
                if plan(&m, &st, &l, &s, &gpu_now(false), &|k| ctx.resolve_path(k))
                    .iter()
                    .any(|i| i.state == "missing" && i.when.starts_with("module:"))
                {
                    spawn(ctx, Job::Check);
                    return;
                }
                true
            }
            _ => false,
        };
        if !quiet {
            return;
        }
        let day_old = now_ms().saturating_sub(rt().last_check_ms.load(Ordering::Relaxed)) >= DAY_MS;
        if day_old {
            spawn(ctx, Job::Check);
        } else if rt().has_pending.load(Ordering::Relaxed) {
            spawn(ctx, Job::Activate);
        }
    }

    fn command(&self, ctx: &ModuleContext, method: &str, args: Value) -> Result<Value, String> {
        let l = Layout::new(&ctx.data_dir);
        let id = || {
            args.get("id")
                .and_then(Value::as_str)
                .ok_or(format!("{method} needs `id`"))
        };
        let (m, _) = current_manifest();
        let model = |id: &str| {
            m.components
                .iter()
                .find(|c| c.id == id && c.group().is_some())
        };
        match method {
            "status" => {}
            "check" => spawn(ctx, Job::CheckNow),
            "setup" => spawn(ctx, Job::Setup),
            "install" => spawn(ctx, Job::Install),
            "cancel" => rt().cancel.store(true, Ordering::Relaxed),
            // The model picker: only on a click, only a listed model that is not here yet.
            "download" => {
                let id = id()?;
                let c = model(id).filter(|c| c.available && l.active_dir(&l.load(), id).is_none());
                if c.is_none() || rt().busy.load(Ordering::Relaxed) {
                    return Err("This model cannot be downloaded now.".into());
                }
                spawn(ctx, Job::Fetch(id.to_string()));
            }
            "use" => pick_model(ctx, id()?)?,
            // Only an installed model that is not the one in use; its folder inside components goes.
            "delete" => {
                let id = id()?;
                let c = model(id).ok_or("unknown model")?;
                if rt().busy.load(Ordering::Relaxed) {
                    return Err("This model cannot be deleted now.".into());
                }
                // In use: picked, or what a setting or the module's answer
                // really points at (after a failed pick, or by the user's hand).
                let key = c.group().unwrap_or_default();
                let ours = normalize(&l.root.join(id));
                let inside = |p: &std::path::Path| normalize(p).starts_with(&ours);
                let v = serde_json::to_value(ctx.settings.get()).unwrap_or(Value::Null);
                let set = install::get_path(&v, key).and_then(Value::as_str);
                let used = set.is_some_and(|p| inside(std::path::Path::new(p)))
                    || ctx.resolve_path(key).is_some_and(|p| inside(&p));
                install::remove(&l, c, |st| {
                    used || chosen(&m, st, c) || !st.active.contains_key(id)
                })?;
            }
            // The folder of the user's own model file; Explorer shows it, the user deletes the file himself.
            "reveal" => {
                let c = model(id()?).ok_or("unknown model")?;
                let dir = own_folder(c, &l, &l.load(), &ctx.settings.get(), &|k| {
                    ctx.resolve_path(k)
                });
                crate::core::platform::open_folder(
                    &dir.ok_or("This model is not a file of yours.")?,
                )?;
            }
            "source" => {
                let c = model(id()?).ok_or("unknown model")?;
                crate::core::platform::open_url(&source_page(&c.files[0].url))?;
            }
            "opt_in" => {
                let id = id()?;
                let on = args
                    .get("on")
                    .and_then(Value::as_bool)
                    .ok_or("opt_in needs `on`")?;
                l.edit(|st| {
                    st.opt_in.retain(|x| x != id);
                    if on {
                        st.opt_in.push(id.to_string());
                    }
                })?;
                if on {
                    spawn(ctx, Job::CheckNow);
                } else if swap_allowed(ctx, true) {
                    // The standard engine takes the settings back.
                    reconcile(ctx);
                }
            }
            "rollback" => {
                let id = id()?;
                let c = m
                    .components
                    .iter()
                    .find(|c| c.id == id)
                    .ok_or("unknown component")?;
                if !swap_allowed(ctx, true) {
                    return Err("Dictation is running; try again when it is done.".into());
                }
                install::rollback(c, &l, &ctx.settings)?;
            }
            _ => return Err(format!("{NAME}: unknown method '{method}'")),
        }
        Ok(status(ctx))
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        rt().cancel.store(true, Ordering::Relaxed);
    }

    /// The core asks here for `engine_dir` and `model_path`, refinement for
    /// its own keys: the installed components (a later one wins, CUDA after
    /// Vulkan when opted in). Nothing is written into the settings for them.
    fn resolve_path(&self, ctx: &ModuleContext, key: &str) -> Option<std::path::PathBuf> {
        let l = Layout::new(&ctx.data_dir);
        let st = l.load();
        let s = ctx.settings.get();
        let (m, _) = current_manifest();
        let comps: Vec<&Component> = m
            .components
            .iter()
            .filter(|c| needed(&m, c, &st, &s))
            .collect();
        install::provided(&comps, &st, &l, key)
    }

    /// The whisper.cpp version, which the core cannot read from the exe:
    /// the installed pack's version, or the version whose pack has exactly
    /// this exe (checksum), or honestly "unknown" with the tested one.
    fn info(&self, ctx: &ModuleContext) -> Vec<(String, String)> {
        whisper_version(ctx)
            .map(|v| vec![("whisper.cpp".to_string(), v)])
            .unwrap_or_default()
    }

    fn tray_items(&self, _ctx: &ModuleContext) -> Vec<super::TrayItem> {
        vec![super::TrayItem {
            label: "Check for updates".into(),
            checked: None,
            method: "check".into(),
            args: Value::Null,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::EventBus;
    use crate::core::settings::{Settings, SettingsStore};
    use std::sync::Arc;

    fn ctx(data: &std::path::Path) -> ModuleContext {
        ModuleContext {
            app: None,
            settings: Arc::new(SettingsStore::in_memory(Settings::default())),
            bus: Arc::new(EventBus::default()),
            data_dir: data.to_path_buf(),
        }
    }

    fn item(id: &str, state: &'static str, when: &str) -> Item {
        Item {
            id: id.into(),
            title: id.into(),
            version: "1".into(),
            installed: None,
            state,
            reason: None,
            size: 1,
            when: when.into(),
            path: None,
            folder: None,
            set_by: None,
        }
    }

    #[test]
    fn own_model_file_resolves_to_its_folder_only() {
        let d = fetch::tests::tmp("reveal");
        let (l, m) = (Layout::new(&d), embedded());
        let c = m
            .components
            .iter()
            .find(|c| c.group() == Some("model_path"))
            .unwrap();
        let file = d.join("mine.bin");
        std::fs::write(&file, b"x").unwrap();
        let s = Settings {
            model_path: Some(file.display().to_string()),
            ..Settings::default()
        };
        let got = own_folder(c, &l, &State::default(), &s, &|_| None);
        assert_eq!(
            got.map(|p| p.canonicalize().unwrap()),
            Some(d.canonicalize().unwrap())
        );
        let gone = Settings {
            model_path: Some(d.join("none.bin").display().to_string()),
            ..Settings::default()
        };
        if !crate::core::engine::resolve_paths(&gone).model.is_file() {
            assert!(own_folder(c, &l, &State::default(), &gone, &|_| None).is_none());
        }
    }

    #[test]
    fn default_on_and_quiet_without_the_app() {
        assert!(Updater.default_enabled());
        let d = fetch::tests::tmp("quiet");
        let c = ctx(&d);
        Updater.init(&c).unwrap();
        Updater.on_event(&c, &Event::Engine { running: false });
        Updater.on_event(&c, &Event::SettingsChanged);
        assert!(!d.join("components").exists(), "no job, nothing written");
    }

    #[test]
    fn what_a_run_installs() {
        let items = vec![
            item("model", "missing", "always"),
            item("engine", "update", "always"),
            item("llama", "missing", "module:refinement"),
            item("cuda", "unavailable", "opt_in"),
            item("x", "current", "always"),
        ];
        assert_eq!(
            to_install(&items, Take::Auto, false),
            vec!["engine", "llama"]
        );
        // Over 200 MB: only with the Download click, also for a module.
        let mut big = item("refine-model", "missing", "module:refinement");
        big.size = 2_740_937_888;
        assert!(to_install(std::slice::from_ref(&big), Take::Auto, true).is_empty());
        assert_eq!(
            to_install(std::slice::from_ref(&big), Take::Consent, true),
            vec!["refine-model"]
        );
        assert_eq!(
            to_install(&items, Take::Setup, true),
            vec!["model"],
            "setup: what is missing and always needed, nothing else"
        );
        let failed = vec![item("engine", "failed", "always")];
        assert!(
            to_install(&failed, Take::Auto, false).is_empty(),
            "not again on its own"
        );
        assert_eq!(
            to_install(&failed, Take::Auto, true),
            vec!["engine"],
            "again when asked"
        );
    }

    #[test]
    fn plan_of_the_shipped_manifest_on_a_fresh_machine() {
        let d = fetch::tests::tmp("plan");
        let l = Layout::new(&d);
        let m = embedded();
        // A path that exists nowhere: nothing is "external".
        let mut s = Settings {
            engine_dir: Some(r"Z:\none".into()),
            model_path: Some(r"Z:\none.bin".into()),
            ..Settings::default()
        };
        let g = gpu::Gpu {
            vulkan: true,
            ..gpu::Gpu::default()
        };
        let items = plan(&m, &State::default(), &l, &s, &g, &|_| None);
        let st = |id: &str| items.iter().find(|i| i.id == id).unwrap().state;
        // With `dev-paths` on the build PC the dev model exists: "external".
        if !crate::core::engine::resolve_paths(&s).model.is_file() {
            assert_eq!(st("whisper-model-large-v3-turbo"), "missing");
        }
        if !crate::core::engine::resolve_paths(&s).exe.is_file() {
            assert_eq!(
                st("whisper-vulkan"),
                "unavailable",
                "engine pack not published yet"
            );
        }
        assert_eq!(st("whisper-cuda"), "off");
        assert_eq!(
            st("llama-server-vulkan"),
            "off",
            "refinement is off by default"
        );
        // No Vulkan: one clear reason instead of a download.
        let items = plan(&m, &State::default(), &l, &s, &gpu::Gpu::default(), &|_| {
            None
        });
        let e = items.iter().find(|i| i.id == "whisper-vulkan").unwrap();
        assert_eq!(e.state, "blocked");
        assert!(e.reason.as_ref().unwrap().contains("Vulkan"));
        // Refinement on: its two components are wanted.
        s.modules
            .insert("refinement".into(), json!({"enabled": true}));
        let items = plan(&m, &State::default(), &l, &s, &g, &|_| None);
        assert_eq!(
            items
                .iter()
                .find(|i| i.id == "llama-server-vulkan")
                .unwrap()
                .state,
            "missing"
        );
    }

    /// Refinement on, and the module already has its runtime and model (dev
    /// default or the user's folder): nothing is downloaded.
    #[test]
    fn module_paths_that_exist_mean_no_download() {
        let d = fetch::tests::tmp("modpaths");
        let l = Layout::new(&d);
        let m = embedded();
        let mut s = Settings::default();
        s.modules
            .insert("refinement".into(), json!({"enabled": true}));
        let g = gpu::Gpu {
            vulkan: true,
            ..gpu::Gpu::default()
        };
        let here = d.clone();
        let ask = |k: &str| k.starts_with("modules.refinement.").then(|| here.clone());
        let items = plan(&m, &State::default(), &l, &s, &g, &ask);
        for id in ["llama-server-vulkan", "refine-model-qwen3.5-4b"] {
            let i = items.iter().find(|i| i.id == id).unwrap();
            assert_eq!(i.state, "external", "{id}");
        }
        assert!(to_install(&items, Take::Auto, false)
            .iter()
            .all(|id| !id.starts_with("llama") && !id.starts_with("refine")));
        // Without the module's answer the runtime is planned, the 2.7 GB model
        // only after the Download click.
        let items = plan(&m, &State::default(), &l, &s, &g, &|_| None);
        let todo = to_install(&items, Take::Auto, false);
        assert!(todo.contains(&"llama-server-vulkan".to_string()));
        assert!(!todo.contains(&"refine-model-qwen3.5-4b".to_string()));
    }

    #[test]
    fn installed_versions_below_min_safe_must_update() {
        let d = fetch::tests::tmp("unsafe");
        let l = Layout::new(&d);
        let mut m = embedded();
        let c = &mut m.components[0];
        assert_eq!(c.id, "whisper-model-large-v3-turbo");
        c.version = "3".into();
        c.min_safe_version = "2".into();
        let id = c.id.clone();
        let mut st = State::default();
        for (v, want) in [("1", "unsafe"), ("2", "update"), ("3", "current")] {
            std::fs::create_dir_all(l.version_dir(&id, v)).unwrap();
            std::fs::write(l.version_dir(&id, v).join(".tfl-tested"), b"ok").unwrap();
            st.active.insert(
                id.clone(),
                install::Active {
                    version: v.into(),
                    previous: None,
                },
            );
            let items = plan(
                &m,
                &st,
                &l,
                &Settings::default(),
                &gpu::Gpu::default(),
                &|_| None,
            );
            assert_eq!(items[0].state, want, "installed {v}");
        }
    }

    #[test]
    fn check_note_says_why_nothing_new_comes() {
        let m = embedded();
        let note = check_note(&m, Source::Embedded).unwrap();
        assert!(note.contains("built into this app"));
        assert_eq!(
            note.contains("not published"),
            m.components
                .iter()
                .any(|c| c.when == "always" && !c.available)
        );
        let mut m2 = m.clone();
        for c in &mut m2.components {
            c.available = true;
        }
        let note = check_note(&m2, Source::Embedded).unwrap();
        assert!(!note.contains("not published"));
        assert_eq!(check_note(&m2, Source::Dev), None);
    }

    /// An outside folder is reported with its path, its folder to open and
    /// whether the user's setting holds it.
    #[test]
    fn external_items_carry_their_path() {
        let d = fetch::tests::tmp("extpath");
        let l = Layout::new(&d);
        let m = embedded();
        let eng = d.join("eng");
        std::fs::create_dir_all(&eng).unwrap();
        std::fs::write(eng.join("whisper-server.exe"), b"x").unwrap();
        let model = d.join("m.bin");
        std::fs::write(&model, b"x").unwrap();
        let mut s = Settings {
            engine_dir: Some(eng.display().to_string()),
            model_path: Some(model.display().to_string()),
            ..Settings::default()
        };
        let g = gpu::Gpu {
            vulkan: true,
            ..gpu::Gpu::default()
        };
        // Env variables would win over the settings; leave them out of the test.
        if std::env::var("TFL_ENGINE_DIR").is_ok() || std::env::var("TFL_MODEL").is_ok() {
            return;
        }
        let items = plan(&m, &State::default(), &l, &s, &g, &|_| None);
        let e = items.iter().find(|i| i.id == "whisper-vulkan").unwrap();
        assert_eq!(e.state, "external");
        assert_eq!(e.path.as_deref(), Some(eng.display().to_string().as_str()));
        assert_eq!(e.folder, e.path);
        assert_eq!(e.set_by.as_deref(), Some("engine_dir"));
        let mo = items
            .iter()
            .find(|i| i.id == "whisper-model-large-v3-turbo")
            .unwrap();
        assert_eq!(
            mo.path.as_deref(),
            Some(model.display().to_string().as_str())
        );
        assert_eq!(mo.folder.as_deref(), Some(d.display().to_string().as_str()));
        assert_eq!(mo.set_by.as_deref(), Some("model_path"));
        // Not external: no path.
        s.engine_dir = Some(
            r"Z:
one"
            .into(),
        );
        let items = plan(&m, &State::default(), &l, &s, &g, &|_| None);
        let e = items.iter().find(|i| i.id == "whisper-vulkan").unwrap();
        if e.state != "external" {
            assert_eq!((e.path.clone(), e.set_by.clone()), (None, None));
        }
    }

    /// The version of an outside engine: honest, and the checksum only
    /// vouches for the exact file we tested.
    #[test]
    fn whisper_version_of_an_outside_engine() {
        if std::env::var("TFL_ENGINE_DIR").is_ok() {
            return;
        }
        let d = fetch::tests::tmp("wver");
        let eng = d.join("eng");
        std::fs::create_dir_all(&eng).unwrap();
        std::fs::write(eng.join("whisper-server.exe"), b"some other build").unwrap();
        let settings = Settings {
            engine_dir: Some(eng.display().to_string()),
            ..Settings::default()
        };
        let c = ModuleContext {
            settings: Arc::new(SettingsStore::in_memory(settings)),
            ..ctx(&d)
        };
        let v = Updater.info(&c);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].0, "whisper.cpp");
        assert_eq!(v[0].1, "unknown (tested with 1.9.5)");
    }

    /// Our own pack names its version; the tested exe in a foreign folder is
    /// recognised by its checksum (skipped where the build PC's pack is absent).
    #[test]
    fn whisper_version_from_the_pack_or_the_checksum() {
        if std::env::var("TFL_ENGINE_DIR").is_ok() {
            return;
        }
        let d = fetch::tests::tmp("wver2");
        let l = Layout::new(&d);
        let dir = l.version_dir("whisper-vulkan", "1.9.5");
        std::fs::create_dir_all(&dir).unwrap();
        for f in [".tfl-tested", ".tfl-active", "whisper-server.exe"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let mut st = State::default();
        st.active.insert(
            "whisper-vulkan".into(),
            install::Active {
                version: "1.9.5".into(),
                previous: None,
            },
        );
        l.save(&st).unwrap();
        let with = |engine_dir: &std::path::Path| ModuleContext {
            settings: Arc::new(SettingsStore::in_memory(Settings {
                engine_dir: Some(engine_dir.display().to_string()),
                ..Settings::default()
            })),
            ..ctx(&d)
        };
        assert_eq!(Updater.info(&with(&dir))[0].1, "1.9.5", "installed pack");
        let tested =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../spikes/rt195/vulkan");
        if tested.join("whisper-server.exe").is_file() {
            assert_eq!(Updater.info(&with(&tested))[0].1, "1.9.5 (tested build)");
        }
    }

    #[test]
    fn status_line_texts() {
        let live = Live::default();
        assert_eq!(status_line(&live, false, &[], &[]), "Nothing to update.");
        let own = item("Speech model", "external", "always");
        let cur = item("Refinement runtime", "current", "module:refinement");
        let off = item("CUDA", "off", "opt_in");
        assert_eq!(
            status_line(&live, false, &[], &[own.clone(), off.clone()]),
            "Using your own folders. Nothing to update."
        );
        assert_eq!(
            status_line(&live, false, &[], &[own, cur.clone(), off.clone()]),
            "Installed parts are current. The rest uses your own folders."
        );
        assert_eq!(
            status_line(&live, false, &[], &[cur, off]),
            "Installed parts are current."
        );
        let u = item("Speech model", "update", "always");
        assert!(status_line(&live, false, &[], std::slice::from_ref(&u))
            .contains("waiting to download"));
        let un = item("engine", "unavailable", "always");
        assert!(status_line(&live, true, &[&un], &[]).contains("not published"));
        let busy = Live {
            phase: "downloading",
            title: "Model".into(),
            done: 50,
            total: 200,
            ..Live::default()
        };
        assert_eq!(
            status_line(&busy, true, &[], &[]),
            "Downloading Model: 25 %."
        );
    }

    /// Replay through `load_manifest`: an older dev manifest falls back to
    /// the built-in one; a newer one is taken and remembered.
    #[test]
    #[cfg(feature = "dev-paths")]
    fn dev_manifest_and_replay() {
        let _g = ENV.locked();
        let d = fetch::tests::tmp("replay");
        let mut m = embedded();
        m.sequence = 0;
        let old = d.join("old.json");
        std::fs::write(&old, serde_json::to_string(&m).unwrap()).unwrap();
        m.sequence = 999;
        let new = d.join("new.json");
        std::fs::write(&new, serde_json::to_string(&m).unwrap()).unwrap();
        let mut st = State::default();
        std::env::set_var("TFL_MANIFEST", &new);
        let (got, src, note) = load_manifest(&mut st, true);
        assert_eq!((got.sequence, src, note), (999, Source::Dev, None));
        assert_eq!(st.last_sequence, 999);
        std::env::set_var("TFL_MANIFEST", &old);
        let (got, src, note) = load_manifest(&mut st, true);
        assert_eq!((got.sequence, src), (embedded().sequence, Source::Embedded));
        assert!(note.unwrap().contains("replay"));
        std::env::remove_var("TFL_MANIFEST");
    }

    /// Release builds (no `dev-paths`) ignore the developer overrides.
    #[test]
    fn overrides_exist_only_in_dev_builds() {
        let _g = ENV.locked();
        let d = fetch::tests::tmp("overrides");
        let mut m = embedded();
        m.sequence = 999;
        let p = d.join("m.json");
        std::fs::write(&p, serde_json::to_string(&m).unwrap()).unwrap();
        std::env::set_var("TFL_MANIFEST", &p);
        std::env::set_var("TFL_UPDATER_AUTO", "1");
        let (_, src, note) = load_manifest(&mut State::default(), true);
        let auto = dev_env("TFL_UPDATER_AUTO").is_some();
        std::env::remove_var("TFL_MANIFEST");
        std::env::remove_var("TFL_UPDATER_AUTO");
        let dev = cfg!(feature = "dev-paths");
        assert_eq!(src, if dev { Source::Dev } else { Source::Embedded });
        assert_eq!(note, None);
        assert_eq!(auto, dev, "TFL_UPDATER_AUTO only in dev builds");
    }

    /// A cut-off state.json must not make installed versions look like
    /// leftovers: nothing is deleted, the file goes to quarantine and the
    /// active version comes back from the markers in its folder.
    #[test]
    fn broken_state_file_deletes_nothing() {
        let d = fetch::tests::tmp("badstate");
        let l = Layout::new(&d);
        let dir = l.version_dir("whisper-vulkan", "1.9.5");
        std::fs::create_dir_all(&dir).unwrap();
        for f in [".tfl-tested", ".tfl-active", "whisper-server.exe"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        std::fs::write(
            l.root.join("state.json"),
            br#"{"active": {"whisper-vulkan": {"vers"#,
        )
        .unwrap();
        reconcile(&ctx(&d));
        assert!(
            dir.join("whisper-server.exe").is_file(),
            "installed version deleted"
        );
        assert!(
            l.root.join("state.json.bad").is_file(),
            "broken file kept for a look"
        );
        assert_eq!(l.load().active["whisper-vulkan"].version, "1.9.5");
    }

    /// A model as if downloaded and tested: version "1" with its file.
    fn fake_model(l: &Layout, st: &mut State, id: &str) -> std::path::PathBuf {
        let m = embedded();
        let c = m.components.iter().find(|c| c.id == id).unwrap();
        let dir = l.version_dir(id, "1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".tfl-tested"), b"ok").unwrap();
        let file = dir.join(c.files[0].name.as_ref().unwrap());
        std::fs::write(&file, b"model").unwrap();
        let a = install::Active {
            version: "1".into(),
            previous: None,
        };
        st.active.insert(id.into(), a);
        l.save(st).unwrap();
        file
    }

    fn model_entry(c: &ModuleContext, id: &str) -> Value {
        let s = Updater.command(c, "status", Value::Null).unwrap();
        let all = s["models"].as_array().unwrap().clone();
        all.into_iter().find(|e| e["id"] == id).unwrap()
    }

    /// Picking a model in the list never downloads: the other models are not
    /// needed, the setup download leaves them out, "use" refuses a missing one.
    #[test]
    fn picking_a_model_downloads_nothing() {
        let d = fetch::tests::tmp("pick-nodl");
        let l = Layout::new(&d);
        let m = embedded();
        let mut s = Settings {
            engine_dir: Some(r"Z:\none".into()),
            model_path: Some(r"Z:\none.bin".into()),
            ..Settings::default()
        };
        s.modules
            .insert("refinement".into(), json!({"enabled": true}));
        let g = gpu::Gpu {
            vulkan: true,
            ..gpu::Gpu::default()
        };
        let items = plan(&m, &State::default(), &l, &s, &g, &|_| None);
        let todo: Vec<String> = [Take::Auto, Take::Setup, Take::Consent]
            .into_iter()
            .flat_map(|t| to_install(&items, t, true))
            .collect();
        let others: Vec<&Component> = m
            .components
            .iter()
            .filter(|c| c.group().is_some() && !chosen(&m, &State::default(), c))
            .collect();
        assert!(others.len() >= 3);
        for c in others {
            assert!(!todo.contains(&c.id), "{}", c.id);
        }
        let c = ctx(&d);
        let e = Updater
            .command(&c, "use", json!({"id": "whisper-model-tiny"}))
            .unwrap_err();
        assert!(e.contains("not downloaded"), "{e}");
        assert!(!rt().busy.load(Ordering::Relaxed));
        assert!(l.load().chosen.is_empty() && !l.root.join("whisper-model-tiny").exists());
        assert_eq!(model_entry(&c, "whisper-model-tiny")["used"], false);
    }

    /// "Delete" removes an installed model, never the one in use or one we do not hold.
    #[test]
    fn delete_refuses_the_model_in_use() {
        let d = fetch::tests::tmp("pick-del");
        let l = Layout::new(&d);
        let mut st = State::default();
        let big = fake_model(&l, &mut st, "whisper-model-large-v3-turbo");
        let tiny = fake_model(&l, &mut st, "whisper-model-tiny");
        let c = ctx(&d);
        let del = |id: &str| Updater.command(&c, "delete", json!({ "id": id }));
        assert!(del("whisper-model-large-v3-turbo").is_err() && big.exists());
        assert!(del("whisper-model-small").is_err(), "not installed");
        assert!(del("../state").is_err());
        del("whisper-model-tiny").unwrap();
        assert!(!tiny.exists() && big.exists());
        assert!(!l.load().active.contains_key("whisper-model-tiny"));
    }

    /// "Use" on an installed model: the engine's next start gets it; back to
    /// the default works too. Refinement gets the file in its setting.
    #[test]
    fn a_picked_model_serves_the_next_dictation() {
        let d = fetch::tests::tmp("pick-use");
        let l = Layout::new(&d);
        let mut st = State::default();
        let big = fake_model(&l, &mut st, "whisper-model-large-v3-turbo");
        let tiny = fake_model(&l, &mut st, "whisper-model-tiny");
        let qwen2 = fake_model(&l, &mut st, "refine-model-qwen3.5-2b");
        let c = ctx(&d);
        assert_eq!(Updater.resolve_path(&c, "model_path"), Some(big.clone()));
        Updater
            .command(&c, "use", json!({"id": "whisper-model-tiny"}))
            .unwrap();
        assert_eq!(Updater.resolve_path(&c, "model_path"), Some(tiny));
        assert_eq!(model_entry(&c, "whisper-model-tiny")["used"], true);
        assert_eq!(
            c.settings.get().model_path,
            None,
            "core keys stay unwritten"
        );
        Updater
            .command(&c, "use", json!({"id": "whisper-model-large-v3-turbo"}))
            .unwrap();
        assert_eq!(Updater.resolve_path(&c, "model_path"), Some(big));
        // Refinement: the answer follows the pick, the settings stay empty.
        let key = "modules.refinement.model_path";
        let set = |c: &ModuleContext| {
            let v = serde_json::to_value(c.settings.get()).unwrap();
            install::get_path(&v, key).cloned()
        };
        c.settings
            .update(
                &json!({"modules": {"refinement": {"enabled": true}}}),
                |_| Ok(()),
            )
            .unwrap();
        Updater
            .command(&c, "use", json!({"id": "refine-model-qwen3.5-2b"}))
            .unwrap();
        assert_eq!(Updater.resolve_path(&c, key), Some(qwen2));
        assert_eq!(set(&c), None, "nothing is written for a module either");
        Updater
            .command(&c, "use", json!({"id": "refine-model-qwen3.5-4b"}))
            .unwrap();
        assert_eq!(set(&c), None);
    }

    /// A downloaded model nobody picked changes no setting; the user's own
    /// file (Advanced) stays when another model is picked.
    #[test]
    fn own_file_wins_and_a_download_alone_changes_nothing() {
        let d = fetch::tests::tmp("pick-own");
        let l = Layout::new(&d);
        let own = d.join("mine.gguf");
        std::fs::write(&own, b"x").unwrap();
        let mut s = Settings::default();
        s.modules
            .insert("refinement".into(), json!({"enabled": true}));
        let c = ModuleContext {
            settings: Arc::new(SettingsStore::in_memory(s)),
            ..ctx(&d)
        };
        // 2B downloaded and unpacked, waiting for activation: installed, not used.
        let mut st = State::default();
        fake_model(&l, &mut st, "refine-model-qwen3.5-2b");
        st.active.clear();
        st.pending
            .insert("refine-model-qwen3.5-2b".into(), "1".into());
        l.save(&st).unwrap();
        let m = embedded();
        activate_pending(&c, &m, &l, true);
        assert_eq!(l.load().active["refine-model-qwen3.5-2b"].version, "1");
        let v = serde_json::to_value(c.settings.get()).unwrap();
        assert_eq!(install::get_path(&v, "modules.refinement.model_path"), None);
        // The user's own file, then "use" 2B: the own file stays and is reported.
        c.settings
            .update(
                &json!({"modules": {"refinement": {"model_path": own}}}),
                |_| Ok(()),
            )
            .unwrap();
        Updater
            .command(&c, "use", json!({"id": "refine-model-qwen3.5-2b"}))
            .unwrap();
        let v = serde_json::to_value(c.settings.get()).unwrap();
        let set = install::get_path(&v, "modules.refinement.model_path").cloned();
        assert_eq!(set, Some(json!(own.display().to_string())));
        let e = model_entry(&c, "refine-model-qwen3.5-2b");
        assert_eq!(
            (e["used"].clone(), e["own"].clone()),
            (json!(true), json!(own.display().to_string()))
        );
        assert_eq!(
            source_page(e["url"].as_str().unwrap()),
            "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/blob/main/Qwen3.5-2B-Q4_K_M.gguf"
        );
    }

    /// A check that took its snapshot before a pick must not bring the old
    /// pick back when it saves.
    #[test]
    fn a_check_does_not_undo_a_pick() {
        let d = fetch::tests::tmp("pick-vs-check");
        let l = Layout::new(&d);
        let mut st = State::default();
        fake_model(&l, &mut st, "whisper-model-large-v3-turbo");
        fake_model(&l, &mut st, "whisper-model-tiny");
        let c = ctx(&d);
        let mut seen = l.load();
        Updater
            .command(&c, "use", json!({"id": "whisper-model-tiny"}))
            .unwrap();
        seen.last_check_ms = 123;
        seen.last_sequence = 7;
        record_check(&l, &seen);
        let now = l.load();
        assert!(now.chosen.values().any(|v| v == "whisper-model-tiny"));
        assert_eq!((now.last_check_ms, now.last_sequence), (123, 7));
    }

    /// The real core services around a context, as the VAD tests build them.
    fn core_ctx(d: &std::path::Path) -> ModuleContext {
        use crate::core::audio::{AudioConfig, Capture};
        use crate::core::engine::Engine;
        use crate::core::pipeline::{Deps, Pipeline};
        use crate::core::settings::MicMode;
        use crate::core::CoreHandles;
        let c = ctx(d);
        let config = AudioConfig {
            mode: MicMode::PushToTalk,
            device: None,
            preroll_ms: 0,
        };
        let (capture, _fed) = Capture::spawn_fed(config, vec![0.0; 16_000 * 5], 16_000);
        let engine = Engine::new(c.bus.clone(), d.join("logs"));
        let pipeline = Pipeline::spawn(Deps {
            capture: capture.clone(),
            engine: engine.clone(),
            settings: c.settings.clone(),
            bus: c.bus.clone(),
            stages: crate::modules::Registry::new(Vec::new()),
            paste: Arc::new(|_| Ok(None)),
        });
        c.bus.attach(CoreHandles {
            pipeline,
            engine,
            capture,
        });
        c
    }

    fn wait_for_state(c: &ModuleContext, idle: bool) {
        let p = c.pipeline().unwrap();
        for _ in 0..400 {
            if (p.state() == PipelineState::Idle) == idle {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("pipeline stays {:?}", p.state());
    }

    /// A pick in the middle of a dictation would let the live text run with
    /// one model and the release with another: it is refused, and nothing is
    /// saved, until the dictation is over.
    #[test]
    fn a_pick_waits_until_the_dictation_is_over() {
        let d = fetch::tests::tmp("pick-during-take");
        let l = Layout::new(&d);
        let mut st = State::default();
        fake_model(&l, &mut st, "whisper-model-large-v3-turbo");
        fake_model(&l, &mut st, "whisper-model-tiny");
        let c = core_ctx(&d);
        let p = c.pipeline().unwrap();
        p.start_take();
        wait_for_state(&c, false);
        let e = Updater
            .command(&c, "use", json!({"id": "whisper-model-tiny"}))
            .unwrap_err();
        assert!(e.contains("Dictation is running"), "{e}");
        assert!(l.load().chosen.is_empty(), "nothing saved mid dictation");
        p.cancel_take();
        wait_for_state(&c, true);
        Updater
            .command(&c, "use", json!({"id": "whisper-model-tiny"}))
            .unwrap();
        assert!(l.load().chosen.values().any(|v| v == "whisper-model-tiny"));
    }

    /// A ctx with refinement switched on.
    fn refine_ctx(d: &std::path::Path) -> ModuleContext {
        let mut s = Settings::default();
        s.modules
            .insert("refinement".into(), json!({"enabled": true}));
        ModuleContext {
            settings: Arc::new(SettingsStore::in_memory(s)),
            ..ctx(d)
        }
    }

    /// No download over 200 MB without a click that names it: the setup card's
    /// click takes exactly what its number sums up (nothing of a module), the
    /// Updates click exactly what its number sums up, a check nothing big.
    #[test]
    fn each_button_takes_what_it_names() {
        let mut model = item("model", "missing", "always");
        model.size = 1_600_000_000;
        let mut engine = item("engine", "missing", "always");
        engine.size = 15_000_000;
        let mut refine = item("refine-model", "missing", "module:refinement");
        refine.size = 2_740_937_888;
        let mut llama = item("llama", "missing", "module:refinement");
        llama.size = 20_000_000;
        let mut newer = item("model2", "update", "always");
        newer.size = 300_000_000;
        let items = vec![model, engine, refine, llama, newer];
        let ids = |t| to_install(&items, t, true);
        assert_eq!(ids(Take::Setup), vec!["model", "engine"]);
        assert_eq!(ids(Take::Consent), vec!["refine-model", "model2"]);
        assert_eq!(ids(Take::Auto), vec!["llama"]);
        let sum = |t| picked(&items, t, true).iter().map(|i| i.size).sum::<u64>();
        assert_eq!(
            sum(Take::Setup),
            1_615_000_000,
            "the card says this and takes this"
        );
        // Every item over the limit is named by exactly one click.
        for i in items.iter().filter(|i| i.size > LARGE) {
            let by = [Take::Setup, Take::Consent]
                .into_iter()
                .filter(|t| picked(&items, *t, true).contains(&i))
                .count();
            assert_eq!(by, 1, "{}", i.id);
        }
    }

    /// The status carries those same sums.
    #[test]
    fn status_sums_are_the_clicks() {
        let d = fetch::tests::tmp("sums");
        let c = refine_ctx(&d);
        let s = Updater.command(&c, "status", Value::Null).unwrap();
        let m = embedded();
        let size = |id: &str| -> u64 {
            m.components
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.files.iter().map(|f| f.size).sum())
                .unwrap()
        };
        // Where the build PC serves the model itself, no setup is listed.
        if s["setup_needed"] == true {
            let n = s["setup_size"].as_u64().unwrap();
            assert!(
                n == 0
                    || n < size("refine-model-qwen3.5-4b") + size("whisper-model-large-v3-turbo")
            );
        }
        assert_eq!(
            s["consent_size"].as_u64().unwrap(),
            size("refine-model-qwen3.5-4b"),
            "the refinement model waits for the Updates click"
        );
    }

    /// An installer build with refinement on and no model yet: the runtime is
    /// not failed for it. It stays pending, unpacked, and is tested when a
    /// model is there.
    #[test]
    fn a_runtime_without_a_model_stays_pending() {
        let d = fetch::tests::tmp("nomodel");
        let l = Layout::new(&d);
        let c = refine_ctx(&d);
        let m = embedded();
        let llama = m
            .components
            .iter()
            .find(|c| c.id == "llama-server-vulkan")
            .unwrap();
        let dir = l.version_dir(&llama.id, &llama.version);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("llama-server.exe"), b"not a program").unwrap();
        l.edit(|st| st.pending.insert(llama.id.clone(), llama.version.clone()))
            .unwrap();
        activate_pending(&c, &m, &l, true);
        let st = l.load();
        assert!(dir.join("llama-server.exe").is_file(), "not deleted");
        assert_eq!(st.pending.get(&llama.id), Some(&llama.version));
        assert!(st.failed.is_empty(), "not failed: {:?}", st.failed);
        assert!(rt().live.locked().error.is_none());
        // A model arrives: the self-test is given it (here it cannot start the fake exe).
        let mut st = l.load();
        let file = fake_model(&l, &mut st, "refine-model-qwen3.5-4b");
        assert_eq!(
            model_for_test(&c, &m, &l, "modules.refinement.model_path"),
            Some(file)
        );
    }

    /// The module asks, the settings stay empty: the installed model and
    /// runtime serve refinement, also when the module is switched on later.
    #[test]
    fn module_paths_are_answered_not_written() {
        let d = fetch::tests::tmp("modanswer");
        let l = Layout::new(&d);
        let mut st = State::default();
        let model = fake_model(&l, &mut st, "refine-model-qwen3.5-4b");
        let c = refine_ctx(&d);
        let key = "modules.refinement.model_path";
        assert_eq!(Updater.resolve_path(&c, key), Some(model.clone()));
        let m = embedded();
        activate_pending(&c, &m, &l, true);
        let v = serde_json::to_value(c.settings.get()).unwrap();
        assert_eq!(install::get_path(&v, key), None);
        // Module off: no answer (nothing needs it); on again: the answer is back.
        let off = ModuleContext {
            settings: Arc::new(SettingsStore::in_memory(Settings::default())),
            ..ctx(&d)
        };
        assert_eq!(Updater.resolve_path(&off, key), None);
        // An old value inside our folder is removed, the user's own stays.
        c.settings
            .update(
                &json!({"modules": {"refinement": {"model_path": model}}}),
                |_| Ok(()),
            )
            .unwrap();
        let comp = m
            .components
            .iter()
            .find(|c| c.id == "refine-model-qwen3.5-4b")
            .unwrap();
        install::apply_settings(comp, &l, &c.settings).unwrap();
        let v = serde_json::to_value(c.settings.get()).unwrap();
        assert_eq!(install::get_path(&v, key), None);
    }

    /// Cancelled downloads leave parts; at start those nobody wants go, a
    /// part of a needed or pending component stays (it is resumed).
    #[test]
    fn parts_nobody_wants_are_removed() {
        let d = fetch::tests::tmp("parts");
        let l = Layout::new(&d);
        let m = embedded();
        let sha = |id: &str| {
            m.components.iter().find(|c| c.id == id).unwrap().files[0]
                .sha256
                .clone()
        };
        let mk = |name: &str| {
            let p = l.part(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
            p
        };
        let needed = mk(&sha("whisper-model-large-v3-turbo"));
        let tiny = mk(&sha("whisper-model-tiny"));
        let stray = mk(&"a".repeat(64));
        let pending = mk(&sha("refine-model-qwen3.5-2b"));
        l.edit(|st| {
            st.pending
                .insert("refine-model-qwen3.5-2b".into(), "1".into())
        })
        .unwrap();
        // The state file must exist as written, or nothing is cleaned.
        reconcile(&ctx(&d));
        assert!(needed.exists(), "needed part kept");
        assert!(!tiny.exists() && !stray.exists(), "unwanted parts gone");
        assert!(pending.exists(), "pending component's part kept");
    }

    /// "Delete" takes the model's part with it.
    #[test]
    fn delete_takes_the_part_too() {
        let d = fetch::tests::tmp("delpart");
        let l = Layout::new(&d);
        let mut st = State::default();
        fake_model(&l, &mut st, "whisper-model-large-v3-turbo");
        fake_model(&l, &mut st, "whisper-model-tiny");
        let m = embedded();
        let tiny = m
            .components
            .iter()
            .find(|c| c.id == "whisper-model-tiny")
            .unwrap();
        let part = l.part(&tiny.files[0].sha256);
        std::fs::create_dir_all(part.parent().unwrap()).unwrap();
        std::fs::write(&part, b"x").unwrap();
        Updater
            .command(&ctx(&d), "delete", json!({"id": "whisper-model-tiny"}))
            .unwrap();
        assert!(!part.exists());
    }

    /// What really serves a model counts, not only what is picked: a setting
    /// that holds a file of the model, or the files being locked, keep it.
    #[test]
    fn delete_looks_at_what_is_in_use_and_files_go_first() {
        let d = fetch::tests::tmp("delinuse");
        let l = Layout::new(&d);
        let mut st = State::default();
        fake_model(&l, &mut st, "refine-model-qwen3.5-4b");
        let two = fake_model(&l, &mut st, "refine-model-qwen3.5-2b");
        let c = refine_ctx(&d);
        let del = |c: &ModuleContext| {
            Updater.command(c, "delete", json!({"id": "refine-model-qwen3.5-2b"}))
        };
        // A pick that failed half way: the setting still names the 2B file.
        c.settings
            .update(
                &json!({"modules": {"refinement": {"model_path": two}}}),
                |_| Ok(()),
            )
            .unwrap();
        assert!(del(&c).is_err() && two.exists());
        c.settings
            .update(
                &json!({"modules": {"refinement": {"model_path": null}}}),
                |_| Ok(()),
            )
            .unwrap();
        // A file that cannot be deleted: the state keeps the model.
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&two)
            .unwrap();
        assert!(del(&c).is_err());
        assert!(l.load().active.contains_key("refine-model-qwen3.5-2b"));
        drop(held);
        del(&c).unwrap();
        assert!(!two.exists() && !l.load().active.contains_key("refine-model-qwen3.5-2b"));
    }

    /// The check and the delete are one step under the state lock: a pick
    /// cannot come in between.
    #[test]
    fn delete_checks_under_the_state_lock() {
        let d = fetch::tests::tmp("dellock");
        let l = Layout::new(&d);
        let mut st = State::default();
        fake_model(&l, &mut st, "whisper-model-tiny");
        let m = embedded();
        let tiny = m
            .components
            .iter()
            .find(|c| c.id == "whisper-model-tiny")
            .unwrap();
        let mut locked = false;
        install::remove(&l, tiny, |_| {
            locked = l.guard_is_held();
            false
        })
        .unwrap();
        assert!(locked, "the lock is held while the decision is made");
    }

    /// A junction inside a component's folder that leads out of the
    /// components folder is not touched by the cleanup.
    #[test]
    fn cleanup_leaves_links_out_of_the_folder_alone() {
        let d = fetch::tests::tmp("junction");
        let l = Layout::new(&d);
        let outside = d.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), b"mine").unwrap();
        let id = l.root.join("whisper-vulkan");
        std::fs::create_dir_all(&id).unwrap();
        let link = id.join("0.9");
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .is_ok_and(|o| o.status.success());
        if !ok {
            return;
        }
        install::cleanup(&l, "whisper-vulkan", &State::default());
        assert!(outside.join("keep.txt").is_file(), "data is safe");
        assert!(link.exists(), "and so is the link itself");
        // The component folder itself a link out: nothing below it is cleaned.
        let linked = l.root.join("other");
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&linked)
            .arg(&outside)
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            std::fs::create_dir_all(outside.join("stuff")).unwrap();
            install::cleanup(&l, "other", &State::default());
            assert!(outside.join("stuff").is_dir());
        }
    }

    /// A refinement model is picked without stopping the speech engine and
    /// without the engine's state; only a running dictation refuses it.
    #[test]
    fn a_refinement_pick_waits_for_the_dictation_only() {
        let d = fetch::tests::tmp("pick-refine");
        let l = Layout::new(&d);
        let mut st = State::default();
        fake_model(&l, &mut st, "refine-model-qwen3.5-4b");
        fake_model(&l, &mut st, "refine-model-qwen3.5-2b");
        let c = core_ctx(&d);
        let p = c.pipeline().unwrap();
        p.start_take();
        wait_for_state(&c, false);
        let e = Updater
            .command(&c, "use", json!({"id": "refine-model-qwen3.5-2b"}))
            .unwrap_err();
        assert!(e.contains("Dictation is running"), "{e}");
        p.cancel_take();
        wait_for_state(&c, true);
        Updater
            .command(&c, "use", json!({"id": "refine-model-qwen3.5-2b"}))
            .unwrap();
        assert!(l
            .load()
            .chosen
            .values()
            .any(|v| v == "refine-model-qwen3.5-2b"));
    }

    static ENV: Mutex<()> = Mutex::new(());
}
