//! Components: speech engine, models and the refinement runtime, installed
//! and kept current from `components/manifest.json` (docs/TECH-CHECK.md T11).
//! Default ON: without it a fresh machine has no way to the engine. Off,
//! or removed from the build, the manual paths in settings still work.
//!
//! When it works (no timer at idle):
//! - App start: one check (manifest, GPU, installed versions).
//! - Later checks only when the last one is a day old, decided on an event
//!   that happens anyway (a dictation ending, the engine stopping, a
//!   settings change). A PC that dictates daily is checked daily; one that
//!   sits idle does nothing.
//! - Switching a module on that needs components (refinement) installs them.
//! - The first install of the speech engine and model waits for the user's
//!   click on "Download" (setup card), because it is 1.6 GB.
//!
//! Downloaded versions are switched in only while the pipeline is idle and
//! the engine is stopped: on the engine's own stop event, or at once when
//! the user asked (then the idle engine is stopped first).
//!
//! `module_call` methods: `status`, `check`, `install`, `cancel`,
//! `opt_in {id, on}`, `rollback {id}`.
//!
//! Developer hooks, read only in builds with the `dev-paths` feature (the
//! installer build has none of them): `TFL_MANIFEST` (path or URL of a dev
//! manifest that may use `file://` and http to 127.0.0.1),
//! `TFL_UPDATER_AUTO=1` (start installs what setup needs, as if the user
//! clicked Download). A release build follows only the manifest inside the
//! exe, or a remote one over HTTPS with a valid minisign signature.

mod fetch;
mod gpu;
mod install;
mod manifest;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use crate::core::pipeline::PipelineState;
use install::{Layout, State};
use manifest::{Component, Manifest, Source};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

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
    lock(&rt().manifest).clone().unwrap_or_else(|| {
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

fn needed(c: &Component, st: &State, s: &crate::core::settings::Settings) -> bool {
    match c.when.as_str() {
        "always" => true,
        "opt_in" => st.opt_in.contains(&c.id),
        w => w
            .strip_prefix("module:")
            .is_some_and(|m| s.module_enabled(m, false)),
    }
}

/// A path for display: "." and ".." folded away and one kind of separator (the
/// build PC's default path reads "src-tauri/../spikes/..."). Only looks at the
/// text of the path, never at links on disk.
fn tidy(p: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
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
        let shown = tidy(&if p.setting == "engine_dir" {
            path.parent().map(std::path::Path::to_path_buf)?
        } else {
            path
        });
        if first.is_none() {
            // Set by the user: the setting itself names this path (not an env variable, not a default).
            let set = install::get_path(&v, &p.setting)
                .and_then(Value::as_str)
                .is_some_and(|t| tidy(std::path::Path::new(t.trim())) == shown);
            first = Some(External {
                shown,
                set_by: set.then(|| p.setting.clone()),
            });
        }
    }
    first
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
            let need = needed(c, st, s);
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

/// What a run installs: updates, missing module components (the user
/// switched the module on), missing setup components only on `install`, a
/// version that failed its self-test only when the user asked. Anything
/// over `LARGE` only on `install` (the Download click).
fn to_install(items: &[Item], install: bool, asked: bool) -> Vec<String> {
    items
        .iter()
        .filter(|i| install || i.size <= LARGE)
        .filter(|i| match i.state {
            "update" | "unsafe" => true,
            "failed" => asked,
            "missing" => install || i.when != "always",
            _ => false,
        })
        .map(|i| i.id.clone())
        .collect()
}

fn gpu_now(refresh: bool) -> gpu::Gpu {
    let mut g = lock(&rt().gpu);
    if refresh || g.is_none() {
        *g = Some(gpu::detect());
    }
    g.clone().unwrap_or_default()
}

fn set_live(ctx: &ModuleContext, f: impl FnOnce(&mut Live), force: bool) {
    f(&mut lock(&rt().live));
    let mut last = lock(&rt().last_emit);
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

#[derive(Clone, Copy, PartialEq)]
enum Job {
    /// Startup, daily or settings change: updates and module components.
    Check,
    /// The user asked ("Check now"): the same, and an idle engine is stopped.
    CheckNow,
    /// "Download" on the setup card: also the missing setup components.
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
        *lock(&rt().manifest) = Some((m, src));
        st.last_check_ms = now_ms();
        rt().last_check_ms
            .store(st.last_check_ms, Ordering::Relaxed);
        let _ = l.save(&st);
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
    let todo = if job == Job::Activate {
        Vec::new()
    } else {
        to_install(&items, job == Job::Install, job != Job::Check)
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
                let mut st = l.load();
                st.pending.insert(c.id.clone(), c.version.clone());
                let _ = l.save(&st);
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
    if job == Job::Install || job == Job::CheckNow {
        log::info!("updater: done");
    }
}

/// Test and switch in every pending version, in manifest order, each one
/// only while swapping is allowed.
fn activate_pending(ctx: &ModuleContext, m: &Manifest, l: &Layout, interactive: bool) {
    for c in &m.components {
        let st = l.load();
        if st.pending.get(&c.id) != Some(&c.version) {
            continue;
        }
        if !swap_allowed(ctx, interactive) {
            log::info!(
                "updater: {} {} waits until dictation is idle",
                c.id,
                c.version
            );
            return;
        }
        let dir = l.version_dir(&c.id, &c.version);
        set_live(
            ctx,
            |x| {
                x.phase = "testing";
                x.title = c.title.clone();
            },
            true,
        );
        let mut s = ctx.settings.get();
        // The installed model, unless the user's own one exists (a dead path
        // in settings would fail the engine's self-test).
        if !s
            .model_path
            .as_deref()
            .is_some_and(|p| std::path::Path::new(p).is_file())
        {
            s.model_path = installed(&m.components, &l.load(), l, "model_path")
                .map(|p| p.display().to_string());
        }
        if let Err(e) = install::test(c, &dir, &s, &ctx.data_dir.join("logs")) {
            let mut st = l.load();
            st.pending.remove(&c.id);
            st.failed.insert(c.id.clone(), c.version.clone());
            let _ = l.save(&st);
            set_live(ctx, |x| x.error = Some(e), true);
            continue;
        }
        // A failed switch keeps the version pending: tried again when idle.
        match install::activate(c, l, &ctx.settings) {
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
        .filter(|c| needed(c, &st, &s) && l.active_dir(&st, &c.id).is_some())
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
        let mut c2 = (*c).clone();
        c2.version = st.active[&c.id].version.clone();
        let dir = l.version_dir(&c.id, &c2.version);
        if let Err(e) = install::apply_settings(&c2, &dir, &l, &ctx.settings) {
            log::warn!("updater: {}: {e}", c.id);
        }
    }
    for c in m.components.iter().filter(|_| !rebuilt) {
        install::cleanup(&l, &c.id, &st);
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
    let live = lock(&rt().live).clone();
    let setup_needed = crate::core::engine::check_paths(&crate::core::engine::resolve_paths_with(
        &s,
        ctx.bus.stages(),
    ))
    .is_err();
    // Needed, not here, and only downloaded after a click (over 200 MB).
    let consent: Vec<&Item> = items
        .iter()
        .filter(|i| i.when != "always" && i.size > LARGE)
        .filter(|i| matches!(i.state, "missing" | "update" | "unsafe"))
        .collect();
    let consent_size: u64 = consent.iter().map(|i| i.size).sum();
    let setup: Vec<&Item> = items
        .iter()
        .filter(|i| i.when == "always" && i.state != "current" && i.state != "external")
        .collect();
    let setup_size: u64 = setup
        .iter()
        .filter(|i| i.state == "missing")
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

/// Core key (`engine_dir`, `model_path`) from the needed, active components.
fn installed(comps: &[Component], st: &State, l: &Layout, key: &str) -> Option<std::path::PathBuf> {
    let all: Vec<&Component> = comps.iter().collect();
    install::provided(&all, st, l, key)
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
        spawn(ctx, if auto { Job::Install } else { Job::Check });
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
        match method {
            "status" => {}
            "check" => spawn(ctx, Job::CheckNow),
            "install" => spawn(ctx, Job::Install),
            "cancel" => rt().cancel.store(true, Ordering::Relaxed),
            "opt_in" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("opt_in needs `id`")?;
                let on = args
                    .get("on")
                    .and_then(Value::as_bool)
                    .ok_or("opt_in needs `on`")?;
                let mut st = l.load();
                st.opt_in.retain(|x| x != id);
                if on {
                    st.opt_in.push(id.to_string());
                }
                l.save(&st)?;
                if on {
                    spawn(ctx, Job::CheckNow);
                } else if swap_allowed(ctx, true) {
                    // The standard engine takes the settings back.
                    reconcile(ctx);
                }
            }
            "rollback" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("rollback needs `id`")?;
                let (m, _) = current_manifest();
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

    /// The core asks here for `engine_dir` and `model_path`: the installed
    /// components (a later one wins, CUDA after Vulkan when opted in).
    fn resolve_path(&self, ctx: &ModuleContext, key: &str) -> Option<std::path::PathBuf> {
        if !install::CORE_KEYS.contains(&key) {
            return None;
        }
        let l = Layout::new(&ctx.data_dir);
        let st = l.load();
        let s = ctx.settings.get();
        let (m, _) = current_manifest();
        let comps: Vec<&Component> = m.components.iter().filter(|c| needed(c, &st, &s)).collect();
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
        assert_eq!(to_install(&items, false, false), vec!["engine", "llama"]);
        // Over 200 MB: only with the Download click, also for a module.
        let mut big = item("refine-model", "missing", "module:refinement");
        big.size = 2_740_937_888;
        assert!(to_install(std::slice::from_ref(&big), false, true).is_empty());
        assert_eq!(
            to_install(std::slice::from_ref(&big), true, true),
            vec!["refine-model"]
        );
        assert_eq!(
            to_install(&items, true, true),
            vec!["model", "engine", "llama"]
        );
        let failed = vec![item("engine", "failed", "always")];
        assert!(
            to_install(&failed, false, false).is_empty(),
            "not again on its own"
        );
        assert_eq!(
            to_install(&failed, false, true),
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
        assert!(to_install(&items, false, false)
            .iter()
            .all(|id| !id.starts_with("llama") && !id.starts_with("refine")));
        // Without the module's answer the runtime is planned, the 2.7 GB model
        // only after the Download click.
        let items = plan(&m, &State::default(), &l, &s, &g, &|_| None);
        let todo = to_install(&items, false, false);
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
    fn display_paths_lose_dots_and_mixed_separators() {
        use std::path::{Path, PathBuf, MAIN_SEPARATOR};
        let sep = MAIN_SEPARATOR.to_string();
        let want = |parts: &[&str]| PathBuf::from(parts.join(&sep));
        assert_eq!(
            tidy(Path::new("D:/x/src-tauri/../spikes/rt195/vulkan")),
            want(&["D:", "x", "spikes", "rt195", "vulkan"])
        );
        assert_eq!(tidy(Path::new("D:/a/./b/../c")), want(&["D:", "a", "c"]));
        assert_eq!(tidy(Path::new("D:/a/b")), want(&["D:", "a", "b"]));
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
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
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
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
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

    static ENV: Mutex<()> = Mutex::new(());
}
