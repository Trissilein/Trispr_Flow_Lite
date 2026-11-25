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
//! Download: what is over 200 MB and not setup), `cancel`; the model picker (docs/ARCHITECTURE.md):
//! `download {id}`, `use {id}`, `reveal {id}`, `source {id}`; the version lists of the engine and the
//! runtime: `download`, `use`, `delete` with `{id, version}` (install and self-test, switch, delete one version).
//! The app's own update (`selfupdate.rs`): "Check now" also looks at the GitHub release endpoint, `app_install`
//! downloads the signed installer and restarts into it; both only on a click, never at the start or on a timer.
//!
//! Developer hooks (only with the `dev-paths` feature, never in the installer
//! build): `TFL_MANIFEST` (path or URL of a dev manifest, may use `file://` and
//! http to 127.0.0.1), `TFL_UPDATER_ENDPOINT` (the app update endpoint, http to
//! 127.0.0.1 in a debug build), `TFL_UPDATER_AUTO=1` (installs what setup needs, as if
//! Download was clicked). A release build follows only the manifest inside the
//! exe; every download is pinned by size and sha256 in it.

mod fetch;
mod install;
mod manifest;
mod selfupdate;
mod upstream;

use super::{Module, ModuleContext};
use crate::core::events::Event;
use crate::core::paths::normalize;
use crate::core::pipeline::PipelineState;
use crate::core::Lock;
use install::{Layout, State};
use manifest::{compare_versions, Component, Manifest, SelfTest, Source};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const NAME: &str = "updater";
const DAY_MS: u64 = 24 * 3600 * 1000;
/// Frontend channel for status and progress.
const EVENT: &str = "tfl:updater";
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
    /// When the tray asked to see a check (ms); the settings window opens the fold for a fresh one.
    shown_ms: AtomicU64,
    has_pending: AtomicBool,
    live: Mutex<Live>,
    manifest: Mutex<Option<(Manifest, Source)>>,
    last_emit: Mutex<Option<Instant>>,
    /// What the last "Check now" found upstream (memory only).
    upstream: Mutex<Option<upstream::Upstream>>,
    /// The app's own update, as the last click found it (memory only).
    app: Mutex<Option<selfupdate::AppUpdate>>,
}

fn rt() -> &'static Runtime {
    static R: OnceLock<Runtime> = OnceLock::new();
    R.get_or_init(Runtime::default)
}

use crate::core::unix_ms as now_ms;

fn embedded() -> Manifest {
    manifest::parse(manifest::EMBEDDED, Source::Embedded).expect("tested in manifest::tests")
}

/// The manifest to follow: the one built into the exe, or a developer's
/// (`TFL_MANIFEST`, `dev-paths` builds). Any failure falls back to the
/// embedded one and says why.
fn load_manifest() -> (Manifest, Source, Option<String>) {
    let base = embedded();
    let Some(url) = dev_env("TFL_MANIFEST") else {
        return (base, Source::Embedded, None);
    };
    match fetch::fetch_text(&url).and_then(|text| manifest::parse(&text, Source::Dev)) {
        Ok(m) => (m, Source::Dev, None),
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
        let (m, s, _) = load_manifest();
        (m, s)
    })
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Item {
    #[serde(skip)]
    id: String,
    title: String,
    version: String,
    installed: Option<String>,
    /// `current`, `update`, `unsafe`, `missing`, `pending`, `failed`, `external`,
    /// `unavailable`, `blocked`, `off`.
    state: &'static str,
    reason: Option<String>,
    #[serde(skip)]
    size: u64,
    #[serde(skip)]
    when: String,
    /// `external` only: the file or folder that serves the component (an
    /// engine is shown by its folder) and where "Open folder" goes.
    path: Option<String>,
    folder: Option<String>,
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
        w => w
            .strip_prefix("module:")
            .is_some_and(|m| s.module_enabled(m, false)),
    }
}

/// A path outside our folder already serves this component (manual
/// setting, env variable, the development default, or what the module that
/// uses it answers for its settings key).
fn external_path(
    c: &Component,
    l: &Layout,
    s: &crate::core::settings::Settings,
    ask: Ask,
) -> Option<std::path::PathBuf> {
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
        first.get_or_insert(shown);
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
    folder_of(&external_path(c, l, s, ask)?)
}

/// The folder a path is in, or the path itself when it is a folder.
fn folder_of(p: &std::path::Path) -> Option<std::path::PathBuf> {
    if p.is_dir() {
        Some(p.to_path_buf())
    } else {
        p.parent().map(std::path::Path::to_path_buf)
    }
}

/// A Vulkan loader is the only requirement a component can have.
fn meets(c: &Component, vulkan: bool) -> Result<(), String> {
    if c.requires.vulkan && !vulkan {
        return Err(
            "No Vulkan driver was found. Install the current driver for your graphics card.".into(),
        );
    }
    Ok(())
}

/// The loader file, not a device: a GPU without a Vulkan driver still fails
/// at the engine self-test with the engine's own message.
fn vulkan_present() -> bool {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::Path::new(&root)
        .join("System32")
        .join("vulkan-1.dll")
        .is_file()
}

fn plan(
    m: &Manifest,
    st: &State,
    l: &Layout,
    s: &crate::core::settings::Settings,
    vulkan: bool,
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
            } else if let Err(r) = meets(c, vulkan) {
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
                    Some(v) if compare_versions(v, &c.min_safe_version).is_lt() => "unsafe",
                    // Picked by hand in the version list: no automatic update replaces it.
                    Some(v) if st.chosen.get(&c.id) == Some(v) => "current",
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
                path: own.as_ref().map(|p| p.display().to_string()),
                folder: own.as_ref().map(|p| {
                    folder_of(p)
                        .unwrap_or_else(|| p.clone())
                        .display()
                        .to_string()
                }),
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
    /// "Install and restart": the app's own update.
    AppInstall,
    /// "Install" in a version list: that version, downloaded and tested, not switched in.
    Version(Box<Component>),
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
    if job == Job::AppInstall {
        if let Err(e) = selfupdate::install(ctx) {
            set_live(ctx, |x| x.error = Some(e), true);
        }
        return;
    }
    if let Job::Version(c) = &job {
        let title = format!("{} {}", c.title, c.version);
        let fresh = Live {
            phase: "downloading",
            title: title.clone(),
            ..Live::default()
        };
        set_live(ctx, |x| *x = fresh, true);
        let r = install_version(ctx, c)
            .map(|()| format!("{title} passed its self-test. Use switches to it."));
        return set_live(ctx, |x| (x.note, x.error) = (r.clone().ok(), r.err()), true);
    }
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
        let (m, src, note) = load_manifest();
        *rt().manifest.locked() = Some((m, src));
        let now = now_ms();
        rt().last_check_ms.store(now, Ordering::Relaxed);
        record_check(&l, now);
        st = l.load();
        set_live(ctx, |x| x.note = note, false);
    }
    if job == Job::CheckNow {
        // The click only: look at the upstream releases, for information (nothing is installed from it).
        let runtime = ctx
            .resolve_path("modules.refinement.server_dir")
            .and_then(|d| upstream::llama_build(&d));
        let found = upstream::check(
            whisper_version(ctx).as_deref(),
            runtime.as_deref(),
            now_ms(),
        );
        *rt().upstream.locked() = Some(found);
        *rt().app.locked() = Some(selfupdate::look(ctx));
    }
    let (m, _) = current_manifest();
    let items = plan(&m, &st, &l, &ctx.settings.get(), vulkan_present(), &|k| {
        ctx.resolve_path(k)
    });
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

/// When the check ran goes into the state as a change of that one field,
/// not as the snapshot taken before the network call: a model picked
/// meanwhile stays picked.
fn record_check(l: &Layout, at_ms: u64) {
    let _ = l.edit(|s| s.last_check_ms = at_ms);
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

/// Remove what older versions wrote into the settings and leftovers of
/// interrupted runs.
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
    for c in live {
        if let Err(e) = install::apply_settings(c, &l, &ctx.settings) {
            log::warn!("updater: {}: {e}", c.id);
        }
    }
    for c in m.components.iter().filter(|_| !rebuilt) {
        install::cleanup(&l, &c.id, &st, c.choice.is_none());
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
    let (m, _) = current_manifest();
    let items = plan(&m, &st, &l, &s, vulkan_present(), &|k| ctx.resolve_path(k));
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
        "versions": versions(&m, &st, &l, &s, &|k| ctx.resolve_path(k)),
        "components": items,
        "upstream": rt().upstream.locked().clone(),
        "app": &*rt().app.locked(),
        "version": env!("CARGO_PKG_VERSION"),
        "show": rt().shown_ms.load(Ordering::Relaxed),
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
                "size": c.files.iter().map(|f| f.size).sum::<u64>(),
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
    may_swap(ctx, key)?;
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

/// A swap of what fills `key` may happen now: the speech engine is stopped for its own files (an idle one at
/// once); refinement needs no engine stop (its server follows the path), only no dictation.
fn may_swap(ctx: &ModuleContext, key: &str) -> Result<(), String> {
    let ok = if matches!(key, "model_path" | "engine_dir") {
        swap_allowed(ctx, true)
    } else {
        ctx.pipeline()
            .is_none_or(|p| p.state() == PipelineState::Idle)
    };
    ok.then_some(())
        .ok_or_else(|| "Dictation is running; try again when it is done.".into())
}

/// The release list of the last "Check now" for the source of `c` (runtime or engine); empty before it.
fn releases(c: &Component) -> Vec<upstream::Release> {
    let up = rt().upstream.locked();
    match (up.as_ref(), runtime_kind(c)) {
        (Some(u), Some(runtime)) => u.of(runtime).releases.clone(),
        _ => Vec::new(),
    }
}

/// `Some(true)` for the refinement runtime (llama.cpp), `Some(false)` for the speech engine (whisper.cpp).
fn runtime_kind(c: &Component) -> Option<bool> {
    match c.selftest {
        SelfTest::LlamaServer { .. } => Some(true),
        SelfTest::WhisperServer { .. } => Some(false),
        SelfTest::File => None,
    }
}

/// A component with a version list (no model choice): the engine or the runtime.
fn versioned<'a>(m: &'a Manifest, id: &str) -> Result<&'a Component, String> {
    let mut all = m.components.iter();
    all.find(|c| c.id == id && c.choice.is_none())
        .ok_or_else(|| "unknown component".into())
}

/// `id` at `version`: the manifest's own (tested) build, or a release of the last check with a Windows Vulkan zip
/// and its digest. What the UI sends is only looked up here, never used as a path or URL.
fn version_component(
    m: &Manifest,
    id: &str,
    version: &str,
    releases: &[upstream::Release],
) -> Result<Component, String> {
    let c = versioned(m, id)?;
    if c.version == version && c.available {
        return Ok(c.clone());
    }
    let a = releases
        .iter()
        .find(|r| r.tag == version && manifest::safe_name(&r.tag))
        .and_then(|r| r.asset.as_ref())
        .ok_or_else(|| format!("{version} is not in the list of the last check."))?;
    let file = manifest::FileRef {
        url: a.url.clone(),
        size: a.size,
        sha256: a.sha256.clone(),
        unpack: "zip".into(),
        name: None,
    };
    Ok(Component {
        version: version.into(),
        files: vec![file],
        contents: Vec::new(),
        ..c.clone()
    })
}

/// Download (size cap and sha256 of the release), unpack into its own version folder and run the self-test. A
/// failed test deletes the folder; the version in use stays. Nothing is switched.
fn install_version(ctx: &ModuleContext, c: &Component) -> Result<(), String> {
    let l = Layout::new(&ctx.data_dir);
    let dir = install::prepare(c, &l, &rt().cancel, &mut |done, total| {
        set_live(ctx, |x| (x.done, x.total) = (done, total), false)
    })?;
    set_live(ctx, |x| x.phase = "testing", true);
    let (m, _) = current_manifest();
    let model = |key: &str| model_for_test(ctx, &m, &l, key);
    install::test(c, &dir, &model, &ctx.data_dir.join("logs"))
}

/// "Use" in a version list: a tested version on this PC becomes the one in use and stays picked. A running
/// refinement server stops on the settings event (its paths changed); the speech engine is stopped first.
fn use_version(ctx: &ModuleContext, id: &str, version: &str) -> Result<(), String> {
    let l = Layout::new(&ctx.data_dir);
    let (m, _) = current_manifest();
    let c = versioned(&m, id)?;
    l.checked_dir(id, version)
        .ok_or_else(|| format!("{version} is not installed."))?;
    may_swap(ctx, c.provides.first().map_or("", |p| p.setting.as_str()))?;
    l.edit(|st| st.chosen.insert(id.into(), version.into()))?;
    let at = Component {
        version: version.into(),
        ..c.clone()
    };
    install::activate(&at, &l, &ctx.settings, true)?;
    ctx.bus.publish(Event::SettingsChanged);
    Ok(())
}

/// One line of a version list.
#[derive(Serialize)]
struct Row {
    version: String,
    date: String,
    size: u64,
    /// `used`, `installed`, `available` (Install), `listed` (nothing to install).
    state: &'static str,
    latest: bool,
    /// The build of the built-in manifest.
    tested: bool,
}

/// What is known of `c`, newest first: the tested versions on this PC, the manifest's build and the releases of the
/// last check (only the tag scheme of the source). `external`: an outside folder serves it, no version is in use.
fn version_rows(
    c: &Component,
    st: &State,
    l: &Layout,
    releases: &[upstream::Release],
    external: bool,
) -> Vec<Row> {
    let build = runtime_kind(c) == Some(true);
    let key = |v: &str| upstream::number(v, build).unwrap_or(v).to_string();
    let mut rows: Vec<Row> = Vec::new();
    let mut add =
        |version: &str, date: &str, size: u64, state: &'static str, tested: bool| match rows
            .iter_mut()
            .find(|r| key(&r.version) == key(version))
        {
            Some(r) => {
                r.tested |= tested;
                if r.date.is_empty() {
                    r.date = date.into();
                }
            }
            None => rows.push(Row {
                version: version.into(),
                date: date.into(),
                size,
                state,
                latest: false,
                tested,
            }),
        };
    let active = st.active.get(&c.id).map(|a| a.version.as_str());
    for v in l.versions(&c.id) {
        let used = !external && active == Some(v.as_str());
        let (size, state) = (
            install::size_of(&l.version_dir(&c.id, &v)),
            if used { "used" } else { "installed" },
        );
        add(&v, "", size, state, v == c.version);
    }
    let state = if c.available { "available" } else { "listed" };
    add(
        &c.version,
        "",
        c.files.iter().map(|f| f.size).sum(),
        state,
        true,
    );
    for r in releases
        .iter()
        .filter(|r| upstream::number(&r.tag, build).is_some())
    {
        let (size, state) = r
            .asset
            .as_ref()
            .map_or((0, "listed"), |a| (a.size, "available"));
        add(&r.tag, &r.date, size, state, false);
    }
    rows.sort_by(|a, b| compare_versions(&key(&b.version), &key(&a.version)));
    if let Some(r) = rows.first_mut().filter(|_| !releases.is_empty()) {
        r.latest = true;
    }
    rows
}

/// The version lists of the engine and the runtime for `status`.
fn versions(
    m: &Manifest,
    st: &State,
    l: &Layout,
    s: &crate::core::settings::Settings,
    ask: Ask,
) -> Vec<Value> {
    m.components
        .iter()
        .filter(|c| c.choice.is_none())
        .map(|c| {
            let rel = releases(c);
            let project = if runtime_kind(c) == Some(true) { "llama.cpp" } else { "whisper.cpp" };
            let note = (!rel.is_empty() && rel.iter().all(|r| r.asset.is_none())).then(|| {
                format!("{project} publishes no Windows Vulkan build, so a newer version needs a new pack from us.")
            });
            let external = external_path(c, l, s, ask).is_some();
            json!({ "id": c.id, "title": c.title, "note": note, "rows": version_rows(c, st, l, &rel, external) })
        })
        .collect()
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
    // Nothing to say: the section shows what runs and what the last check found.
    String::new()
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

    /// Refinement asks `resolve_path` in its `init`: be on before it.
    fn init_order(&self) -> i32 {
        -10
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
                if plan(&m, &st, &l, &s, vulkan_present(), &|k| ctx.resolve_path(k))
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
        // A version list sends a version with the id; it is only looked up (`version_component`, `checked_dir`).
        let version = args.get("version").and_then(Value::as_str);
        match method {
            "status" => {}
            "check" => spawn(ctx, Job::CheckNow),
            // The tray: open the settings at Updates, then check there.
            "show" => {
                rt().shown_ms.store(now_ms(), Ordering::Relaxed);
                if let Some(app) = &ctx.app {
                    crate::app::open_settings_window(app);
                }
                spawn(ctx, Job::CheckNow)
            }
            "setup" => spawn(ctx, Job::Setup),
            "install" => spawn(ctx, Job::Install),
            "app_install" => spawn(ctx, Job::AppInstall),
            "cancel" => rt().cancel.store(true, Ordering::Relaxed),
            "download" if version.is_some() => {
                let id = id()?;
                let list = versioned(&m, id).map(releases);
                let c = version_component(
                    &m,
                    id,
                    version.unwrap_or_default(),
                    &list.unwrap_or_default(),
                )?;
                // A runtime without its model cannot be tested: say so before the download.
                if let Some(key) = install::needs_model(&c) {
                    if model_for_test(ctx, &m, &l, key).is_none() {
                        return Err(format!(
                            "{} needs its model for the self-test; install the model first.",
                            c.title
                        ));
                    }
                }
                spawn(ctx, Job::Version(Box::new(c)));
            }
            "use" if version.is_some() => use_version(ctx, id()?, version.unwrap_or_default())?,
            "delete" if version.is_some() => {
                let id = id()?;
                if rt().busy.load(Ordering::Relaxed) || versioned(&m, id).is_err() {
                    return Err("This version cannot be deleted now.".into());
                }
                install::remove_version(&l, id, version.unwrap_or_default())?;
            }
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
            _ => return Err(format!("{NAME}: unknown method '{method}'")),
        }
        Ok(status(ctx))
    }

    fn shutdown(&self, _ctx: &ModuleContext) {
        rt().cancel.store(true, Ordering::Relaxed);
    }

    /// The core asks here for `engine_dir` and `model_path`, refinement for
    /// its own keys: the installed components. Nothing is written into the settings for them.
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
            method: "show".into(),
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
            item("engine2", "unavailable", "always"),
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
        let g = true; // a Vulkan loader is there
        let items = plan(&m, &State::default(), &l, &s, g, &|_| None);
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
        assert_eq!(
            st("llama-server-vulkan"),
            "off",
            "refinement is off by default"
        );
        // No Vulkan: one clear reason instead of a download.
        let items = plan(&m, &State::default(), &l, &s, false, &|_| None);
        let e = items.iter().find(|i| i.id == "whisper-vulkan").unwrap();
        assert_eq!(e.state, "blocked");
        assert!(e.reason.as_ref().unwrap().contains("Vulkan"));
        // Refinement on: its two components are wanted.
        s.modules
            .insert("refinement".into(), json!({"enabled": true}));
        let items = plan(&m, &State::default(), &l, &s, g, &|_| None);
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
        let g = true; // a Vulkan loader is there
        let here = d.clone();
        let ask = |k: &str| k.starts_with("modules.refinement.").then(|| here.clone());
        let items = plan(&m, &State::default(), &l, &s, g, &ask);
        for id in ["llama-server-vulkan", "refine-model-qwen3.5-4b"] {
            let i = items.iter().find(|i| i.id == id).unwrap();
            assert_eq!(i.state, "external", "{id}");
        }
        assert!(to_install(&items, Take::Auto, false)
            .iter()
            .all(|id| !id.starts_with("llama") && !id.starts_with("refine")));
        // Without the module's answer the runtime is planned, the 2.7 GB model
        // only after the Download click.
        let items = plan(&m, &State::default(), &l, &s, g, &|_| None);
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
            st.active
                .insert(id.clone(), install::Active { version: v.into() });
            let items = plan(&m, &st, &l, &Settings::default(), false, &|_| None);
            assert_eq!(items[0].state, want, "installed {v}");
        }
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
        let g = true; // a Vulkan loader is there
                      // Env variables would win over the settings; leave them out of the test.
        if std::env::var("TFL_ENGINE_DIR").is_ok() || std::env::var("TFL_MODEL").is_ok() {
            return;
        }
        let items = plan(&m, &State::default(), &l, &s, g, &|_| None);
        let e = items.iter().find(|i| i.id == "whisper-vulkan").unwrap();
        assert_eq!(e.state, "external");
        assert_eq!(e.path.as_deref(), Some(eng.display().to_string().as_str()));
        assert_eq!(e.folder, e.path);
        let mo = items
            .iter()
            .find(|i| i.id == "whisper-model-large-v3-turbo")
            .unwrap();
        assert_eq!(
            mo.path.as_deref(),
            Some(model.display().to_string().as_str())
        );
        assert_eq!(mo.folder.as_deref(), Some(d.display().to_string().as_str()));
        // Not external: no path.
        s.engine_dir = Some(
            r"Z:
one"
            .into(),
        );
        let items = plan(&m, &State::default(), &l, &s, g, &|_| None);
        let e = items.iter().find(|i| i.id == "whisper-vulkan").unwrap();
        if e.state != "external" {
            assert_eq!(e.path, None);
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
        let own = item("Speech model", "external", "always");
        let off = item("Refinement model", "off", "module:refinement");
        assert_eq!(status_line(&live, false, &[], &[]), "");
        assert_eq!(status_line(&live, false, &[], &[own, off]), "");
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

    /// A dev manifest (`dev-paths` builds) is taken; a broken one falls back
    /// to the built-in one and says why.
    #[test]
    #[cfg(feature = "dev-paths")]
    fn dev_manifest_is_taken_and_a_broken_one_falls_back() {
        let _g = ENV.locked();
        let d = fetch::tests::tmp("devmanifest");
        let mut m = embedded();
        m.components[0].title = "From a dev manifest".into();
        let new = d.join("new.json");
        std::fs::write(&new, serde_json::to_string(&m).unwrap()).unwrap();
        std::env::set_var("TFL_MANIFEST", &new);
        let (got, src, note) = load_manifest();
        assert_eq!(
            (got.components[0].title.as_str(), src, note),
            ("From a dev manifest", Source::Dev, None)
        );
        std::fs::write(&new, b"{ nope").unwrap();
        let (got, src, note) = load_manifest();
        assert_eq!(got, embedded());
        assert_eq!(src, Source::Embedded);
        assert!(note.unwrap().contains("Manifest not loaded"));
        std::env::remove_var("TFL_MANIFEST");
    }

    /// Release builds (no `dev-paths`) ignore the developer overrides.
    #[test]
    fn overrides_exist_only_in_dev_builds() {
        let _g = ENV.locked();
        let d = fetch::tests::tmp("overrides");
        let mut m = embedded();
        m.components[0].title = "From a dev manifest".into();
        let p = d.join("m.json");
        std::fs::write(&p, serde_json::to_string(&m).unwrap()).unwrap();
        std::env::set_var("TFL_MANIFEST", &p);
        std::env::set_var("TFL_UPDATER_AUTO", "1");
        let (_, src, note) = load_manifest();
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
        let g = true; // a Vulkan loader is there
        let items = plan(&m, &State::default(), &l, &s, g, &|_| None);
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
            e["page"],
            "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/blob/f6d5376be1edb4d416d56da11e5397a961aca8ae/Qwen3.5-2B-Q4_K_M.gguf"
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
        Updater
            .command(&c, "use", json!({"id": "whisper-model-tiny"}))
            .unwrap();
        record_check(&l, 123);
        let now = l.load();
        assert!(now.chosen.values().any(|v| v == "whisper-model-tiny"));
        assert_eq!(now.last_check_ms, 123);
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
            locked = install::STATE_LOCK.try_lock().is_err();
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
        install::cleanup(&l, "whisper-vulkan", &State::default(), true);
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
            install::cleanup(&l, "other", &State::default(), true);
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

    const LLAMA: &str = "llama-server-vulkan";

    /// A tested runtime version on this PC.
    fn fake_version(l: &Layout, v: &str) {
        let dir = l.version_dir(LLAMA, v);
        std::fs::create_dir_all(&dir).unwrap();
        for f in [".tfl-tested", "llama-server.exe"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
    }

    /// Refinement on, with a model file for the runtime's self-test.
    fn runtime_ctx(d: &std::path::Path) -> ModuleContext {
        let model = d.join("m.gguf");
        std::fs::write(&model, b"gguf").unwrap();
        let c = refine_ctx(d);
        let set = json!({"modules": {"refinement": {"model_path": model}}});
        c.settings.update(&set, |_| Ok(())).unwrap();
        c
    }

    /// A release whose zip is served locally; `sha` is what the release claims.
    fn served(tag: &str, zip: &[u8], sha: String) -> (upstream::Release, fetch::tests::Server) {
        let srv = fetch::tests::serve(zip.to_vec(), None, true);
        let asset = upstream::Asset {
            name: format!("llama-{tag}-bin-win-vulkan-x64.zip"),
            url: srv.url.clone(),
            size: zip.len() as u64,
            sha256: sha,
        };
        let r = upstream::Release {
            tag: tag.into(),
            date: "2026-11-24".into(),
            asset: Some(asset),
        };
        (r, srv)
    }

    /// Only a tag of the stored list (with its zip and digest) or the manifest's build can be installed.
    #[test]
    fn a_tag_not_in_the_stored_list_is_refused() {
        let m = embedded();
        let list = upstream::parse_releases(include_str!("fixtures/llama-releases.json")).unwrap();
        let c = version_component(&m, LLAMA, "b12671", &list).unwrap();
        assert_eq!((c.version.as_str(), c.files[0].size), ("b12671", 39041005));
        assert!(c.files[0]
            .url
            .starts_with("https://github.com/ggml-org/llama.cpp/"));
        assert!(
            c.contents.is_empty()
                && c.provides
                    == m.components
                        .iter()
                        .find(|c| c.id == LLAMA)
                        .unwrap()
                        .provides
        );
        let tested = version_component(&m, LLAMA, "b12569", &[]).unwrap();
        assert!(
            !tested.contents.is_empty(),
            "the tested build keeps its pinned contents"
        );
        for (id, v) in [
            (LLAMA, "b99999"),
            (LLAMA, "../x"),
            ("whisper-model-tiny", "1"),
            ("nope", "b12671"),
        ] {
            assert!(version_component(&m, id, v, &list).is_err(), "{id} {v}");
        }
        let mut bad = list.clone();
        bad[0].tag = "..".into();
        assert!(
            version_component(&m, LLAMA, "..", &bad).is_err(),
            "unsafe tag"
        );
        bad[0].asset = None;
        bad[0].tag = "b12671".into();
        assert!(
            version_component(&m, LLAMA, "b12671", &bad).is_err(),
            "no zip"
        );
        // Through the command: nothing checked yet, so nothing to install.
        let d = fetch::tests::tmp("tag-refused");
        let e = Updater
            .command(
                &runtime_ctx(&d),
                "download",
                json!({"id": LLAMA, "version": "b12671"}),
            )
            .unwrap_err();
        assert!(e.contains("not in the list"), "{e}");
        assert!(!d.join("components").join(LLAMA).exists());
    }

    /// A zip whose sha256 is not the release's digest is deleted; nothing is left and the version in use stays.
    #[test]
    fn a_wrong_digest_is_refused_and_leaves_nothing() {
        let d = fetch::tests::tmp("wrong-digest");
        let l = Layout::new(&d);
        let c = runtime_ctx(&d);
        fake_version(&l, "b1");
        l.edit(|st| {
            st.active.insert(
                LLAMA.into(),
                install::Active {
                    version: "b1".into(),
                },
            )
        })
        .unwrap();
        let zip = install::tests::zip_bytes(&[("llama-server.exe", b"real")]);
        let (r, _srv) = served("b2", &zip, fetch::tests::sha(b"something else"));
        let comp = version_component(&embedded(), LLAMA, "b2", &[r]).unwrap();
        let e = install_version(&c, &comp).unwrap_err();
        assert!(e.contains("checksum mismatch"), "{e}");
        assert_eq!(l.versions(LLAMA), ["b1"]);
        let left: Vec<_> = std::fs::read_dir(l.root.join(LLAMA))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left, ["b1"], "no staging, no folder");
        assert!(
            !l.root.join("downloads").read_dir().unwrap().any(|_| true),
            "no part"
        );
        assert_eq!(l.load().active[LLAMA].version, "b1");
    }

    /// A runtime that cannot start fails its self-test: its folder goes, the active version stays, nothing switches.
    #[test]
    fn a_failed_self_test_keeps_the_version_in_use() {
        let d = fetch::tests::tmp("version-selftest");
        let l = Layout::new(&d);
        let c = runtime_ctx(&d);
        fake_version(&l, "b1");
        l.edit(|st| {
            st.active.insert(
                LLAMA.into(),
                install::Active {
                    version: "b1".into(),
                },
            )
        })
        .unwrap();
        let zip = install::tests::zip_bytes(&[("llama-server.exe", b"not a program")]);
        let (r, _srv) = served("b2", &zip, fetch::tests::sha(&zip));
        let comp = version_component(&embedded(), LLAMA, "b2", &[r]).unwrap();
        let e = install_version(&c, &comp).unwrap_err();
        assert!(
            e.contains("failed its self-test, the version in use stays"),
            "{e}"
        );
        assert_eq!(l.versions(LLAMA), ["b1"]);
        assert!(!l.version_dir(LLAMA, "b2").exists());
        assert_eq!(
            Updater.resolve_path(&c, "modules.refinement.server_dir"),
            Some(l.version_dir(LLAMA, "b1"))
        );
        // Without a model nothing can be tested: refused before any download.
        let bare = refine_ctx(&fetch::tests::tmp("version-nomodel"));
        let e = Updater.command(&bare, "download", json!({"id": LLAMA, "version": "b12569"}));
        assert!(e.unwrap_err().contains("needs its model"));
    }

    /// Use switches between tested versions and the pick holds against the manifest; Delete never takes the one in
    /// use, nor anything that is not an installed version.
    #[test]
    fn switch_and_delete_rules() {
        let d = fetch::tests::tmp("switch");
        let l = Layout::new(&d);
        let c = runtime_ctx(&d);
        for v in ["b20000", "b20001"] {
            fake_version(&l, v);
        }
        l.edit(|st| {
            st.active.insert(
                LLAMA.into(),
                install::Active {
                    version: "b20000".into(),
                },
            )
        })
        .unwrap();
        let call =
            |method: &str, v: &str| Updater.command(&c, method, json!({"id": LLAMA, "version": v}));
        let key = "modules.refinement.server_dir";
        let state = || {
            let items = plan(&embedded(), &l.load(), &l, &c.settings.get(), true, &|_| {
                None
            });
            items.iter().find(|i| i.id == LLAMA).unwrap().state
        };
        assert_eq!(state(), "update", "not picked: the manifest's build is due");
        call("use", "b20001").unwrap();
        assert_eq!(
            Updater.resolve_path(&c, key),
            Some(l.version_dir(LLAMA, "b20001"))
        );
        assert_eq!(state(), "current", "picked by hand: no automatic update");
        assert!(call("delete", "b20001").unwrap_err().contains("in use"));
        assert!(
            call("use", "b9").is_err()
                && call("use", "..").is_err()
                && call("delete", "..").is_err()
        );
        let rows = &Updater.command(&c, "status", Value::Null).unwrap()["versions"];
        let runtime = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == LLAMA)
            .unwrap();
        let states: Vec<String> = runtime["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| format!("{} {}", r["version"], r["state"]))
            .collect();
        assert_eq!(
            states,
            [
                r#""b20001" "used""#,
                r#""b20000" "installed""#,
                r#""b12569" "available""#
            ]
        );
        call("use", "b20000").unwrap();
        call("delete", "b20001").unwrap();
        assert_eq!(l.versions(LLAMA), ["b20000"]);
        assert_eq!(
            Updater.resolve_path(&c, key),
            Some(l.version_dir(LLAMA, "b20000"))
        );
        assert!(call("delete", "b20001").is_err(), "gone");
        // A model has no version list: delete with a version is refused.
        let e = Updater.command(
            &c,
            "delete",
            json!({"id": "whisper-model-tiny", "version": "1"}),
        );
        assert!(e.is_err());
    }

    /// The list merges what is here, the manifest's build and the last check, newest first, one line per version.
    #[test]
    fn the_version_list_merges_and_marks_the_latest() {
        let d = fetch::tests::tmp("rows");
        let l = Layout::new(&d);
        let m = embedded();
        let c = m.components.iter().find(|c| c.id == LLAMA).unwrap();
        fake_version(&l, "b12569");
        fake_version(&l, "b12671");
        let mut st = State::default();
        st.active.insert(
            LLAMA.into(),
            install::Active {
                version: "b12569".into(),
            },
        );
        let list = upstream::parse_releases(include_str!("fixtures/llama-releases.json")).unwrap();
        let rows = version_rows(c, &st, &l, &list, false);
        let got: Vec<_> = rows
            .iter()
            .map(|r| (r.version.as_str(), r.state, r.latest, r.tested))
            .collect();
        assert_eq!(
            got,
            [
                ("b12671", "installed", true, false),
                ("b12670", "available", false, false),
                ("b12669", "available", false, false),
                ("b12569", "used", false, true)
            ]
        );
        assert_eq!(rows[0].date, "2026-11-24", "date from the release");
        assert_eq!(rows[1].size, list[1].asset.as_ref().unwrap().size);
        assert!(
            !version_rows(c, &st, &l, &[], false)
                .iter()
                .any(|r| r.latest),
            "no check, no latest"
        );
        assert!(
            version_rows(c, &st, &l, &[], true)
                .iter()
                .all(|r| r.state != "used"),
            "own folder serves"
        );
        // The engine: whisper.cpp's tags of the other scheme are left out, a release without a zip is only listed.
        let e = m
            .components
            .iter()
            .find(|c| c.id == "whisper-vulkan")
            .unwrap();
        let w = upstream::parse_releases(include_str!("fixtures/whisper-releases.json")).unwrap();
        let rows = version_rows(e, &State::default(), &l, &w, false);
        let got: Vec<_> = rows
            .iter()
            .map(|r| (r.version.as_str(), r.state, r.latest))
            .collect();
        assert_eq!(
            got,
            [
                ("v1.9.6", "listed", true),
                ("1.9.5", "listed", false),
                ("v1.9.4", "listed", false)
            ]
        );
    }

    /// state.json files of 0.4.0 (one version) and of 0.2.0 (`previous`, `opt_in`, `last_sequence`) load as they
    /// are; a previous version still on disk shows up as installed.
    #[test]
    fn old_state_files_load() {
        for (name, text) in [
            ("state-0.4.0", include_str!("fixtures/state-0.4.0.json")),
            (
                "state-previous",
                include_str!("fixtures/state-previous.json"),
            ),
        ] {
            let d = fetch::tests::tmp(name);
            let l = Layout::new(&d);
            for v in ["b12569", "b12500"] {
                fake_version(&l, v);
            }
            std::fs::write(l.root.join("state.json"), text).unwrap();
            let (st, rebuilt) = l.load_checked();
            assert!(
                !rebuilt && !l.root.join("state.json.bad").exists(),
                "{name}"
            );
            assert_eq!(st.active[LLAMA].version, "b12569", "{name}");
            assert!(st.last_check_ms > 0, "{name}");
            reconcile(&ctx(&d));
            let m = embedded();
            let c = m.components.iter().find(|c| c.id == LLAMA).unwrap();
            let rows = version_rows(c, &l.load(), &l, &[], false);
            let got: Vec<_> = rows.iter().map(|r| (r.version.as_str(), r.state)).collect();
            assert_eq!(got, [("b12569", "used"), ("b12500", "installed")], "{name}");
        }
    }

    /// The one real run (network, GPU, the refinement model): `TFL_E2E_DATA` (data folder with `settings.json`,
    /// refinement on, and the tested build b12569 installed), `TFL_E2E_EXE` (an exe without `dev-paths`, so the
    /// installed runtime is the one refinement starts), `TFL_E2E_WAV`. The list is the recorded check of 2026-11-24.
    #[test]
    #[ignore = "downloads llama.cpp b12671 (39 MB) and runs llama-server; run by hand"]
    fn real_runtime_install_use_back_and_delete() {
        let env = |k: &str| std::env::var(k).unwrap();
        let d = std::path::PathBuf::from(env("TFL_E2E_DATA"));
        let text = std::fs::read_to_string(d.join("settings.json")).unwrap();
        let c = ModuleContext {
            settings: Arc::new(SettingsStore::in_memory(
                crate::core::settings::parse_tolerant(&text).unwrap(),
            )),
            ..ctx(&d)
        };
        let runtime = upstream::Verdict {
            state: "newer",
            text: String::new(),
            releases: upstream::parse_releases(include_str!("fixtures/llama-releases.json"))
                .unwrap(),
        };
        let engine = upstream::Verdict {
            releases: Vec::new(),
            ..runtime.clone()
        };
        *rt().upstream.locked() = Some(upstream::Upstream {
            at: now_ms(),
            engine,
            runtime,
        });
        let call =
            |method: &str, v: &str| Updater.command(&c, method, json!({"id": LLAMA, "version": v}));
        let rows = |c: &ModuleContext| {
            let s = Updater.command(c, "status", Value::Null).unwrap();
            let v = s["versions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == LLAMA)
                .cloned()
                .unwrap();
            println!("{}", v["rows"]);
        };
        let t = Instant::now();
        rows(&c);
        // One download only: a second run finds the version installed and goes on from there.
        if !Layout::new(&d)
            .versions(LLAMA)
            .contains(&"b12671".to_string())
        {
            call("download", "b12671").unwrap();
            while rt().busy.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
            let live = rt().live.locked().clone();
            println!(
                "install + self-test: {} ms, {:?}",
                t.elapsed().as_millis(),
                live
            );
            assert!(live.error.is_none());
        }
        let t = Instant::now();
        call("use", "b12671").unwrap();
        println!("use b12671: {} ms", t.elapsed().as_millis());
        rows(&c);
        let t = Instant::now();
        let mut cmd = std::process::Command::new(env("TFL_E2E_EXE"));
        cmd.args(["--selftest", &env("TFL_E2E_WAV")])
            .env("TFL_DATA_DIR", &d)
            .env("TFL_REFINE_WAIT", "1");
        crate::core::platform::hide_console(&mut cmd);
        let out = cmd.output().unwrap();
        println!(
            "selftest {} ms: {}",
            t.elapsed().as_millis(),
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(out.status.success());
        let r: Value = serde_json::from_slice(&out.stdout).unwrap();
        let tech = r["tech"].to_string();
        assert!(tech.contains("llama.cpp build 12671"), "{tech}");
        let stage = &r["stages"][0];
        assert!(
            stage["module"] == "refinement"
                && ["changed", "unchanged"].contains(&stage["outcome"].as_str().unwrap()),
            "{stage}"
        );
        let t = Instant::now();
        call("use", "b12569").unwrap();
        call("delete", "b12671").unwrap();
        println!(
            "back to b12569 and delete b12671: {} ms",
            t.elapsed().as_millis()
        );
        rows(&c);
        assert_eq!(Layout::new(&d).versions(LLAMA), ["b12569"]);
    }

    /// The app's own update is looked up only after a click: not at the start, not by the daily check, not by
    /// an event, and `status` only reads. The online part has one call site, inside the `CheckNow` branch.
    #[test]
    fn the_app_update_waits_for_the_click() {
        use std::sync::atomic::Ordering::Relaxed;
        let d = fetch::tests::tmp("appclick");
        let c = ctx(&d);
        let before = selfupdate::LOOKS.load(Relaxed);
        Updater.init(&c).unwrap();
        Updater.on_event(&c, &Event::Engine { running: false });
        run(&c, Job::Check);
        run(&c, Job::Activate);
        Updater.command(&c, "status", Value::Null).unwrap();
        assert_eq!(selfupdate::LOOKS.load(Relaxed), before);
        let src = include_str!("mod.rs");
        let prod = &src[..src.find("mod tests {").unwrap()];
        assert_eq!(prod.matches("selfupdate::look(").count(), 1);
        let at = prod.find("selfupdate::look(").unwrap();
        assert!(at - prod[..at].rfind("if job == Job::CheckNow").unwrap() < 900);
    }

    #[test]
    fn app_update_verdicts() {
        let ok = selfupdate::verdict(Ok(None));
        assert_eq!(ok.state, "ok");
        assert!(ok.text.contains(env!("CARGO_PKG_VERSION")));
        let bad = selfupdate::verdict(Err("timed out".into()));
        assert_eq!(
            (bad.state, bad.text.as_str()),
            ("error", "Could not check: timed out")
        );
    }

    static ENV: Mutex<()> = Mutex::new(());
}
