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
//! `module_call` methods, the app's own update (`selfupdate.rs`, only on a click) and the developer hooks
//! (`dev-paths` builds only): docs/ARCHITECTURE.md ("updater"). A release build follows only the manifest inside the
//! exe; every download is pinned by size and sha256 in it. The engine and the runtime are always the build the
//! manifest ships; no version choice.

mod fetch;
mod install;
mod manifest;
mod probe;
mod selfupdate;

use super::{Module, ModuleContext};
use crate::core::engine::{self, vulkan_present};
use crate::core::events::{Event, EventBus};
use crate::core::paths::{normalize, Source as PathSource};
use crate::core::pipeline::PipelineState;
use crate::core::settings::{Settings, SettingsStore};
use crate::core::Lock;
use install::{models_dir, Layout, State};
use manifest::{compare_versions, Component, Manifest, Source};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const NAME: &str = "updater";
const DAY_MS: u64 = 24 * 3600 * 1000;
/// Frontend channel for status and progress.
const EVENT: &str = "tfl:updater";
/// A component bigger than this is never downloaded on its own, also not when a module that needs it is
/// switched on: the model list's Download or the setup card's click starts it.
const LARGE: u64 = 200 * 1024 * 1024;

/// What enabled modules (not this one) say they already have for a settings
/// key: `Module::resolve_path` through the registry. `None` in tests.
type Ask<'a> = &'a dyn Fn(&str) -> Option<PathBuf>;

#[derive(Clone, Debug, Default, Serialize)]
struct Live {
    /// `idle`, `checking`, `downloading`, `testing`.
    phase: &'static str,
    title: String,
    done: u64,
    total: u64,
    /// A failure of the whole run (not of one component).
    error: Option<String>,
    note: Option<String>,
    /// One result per component this run touched.
    parts: Vec<Part>,
}

/// What one component came to in this run: `ok`, `repaired` or `failed` (then `message` says what to do).
#[derive(Clone, Debug, Serialize)]
struct Part {
    id: String,
    title: String,
    state: &'static str,
    message: Option<String>,
}

/// Records the result of `c` (replaces an earlier one of this run).
fn part(ctx: &ModuleContext, c: &Component, state: &'static str, message: Option<String>) {
    set_live(ctx, true, |x| {
        x.parts.retain(|p| p.id != c.id);
        x.parts.push(Part {
            id: c.id.clone(),
            title: c.title.clone(),
            state,
            message,
        });
    });
}

/// The sentence for a failed component: a permanent "not there" says where to get it by hand; anything else keeps
/// the cause ("Try again later", the connection).
fn failure(c: &Component, l: &Layout, e: &str) -> String {
    let Some(url) = fetch::unavailable(e) else {
        return format!("{}: {e}", c.title);
    };
    let how = if url.ends_with(".zip") {
        "unzip it into"
    } else {
        "copy it into"
    };
    format!(
        "{} is not available for download. Get it from {url}, {how} {}, then press Choose folder and pick {}.",
        c.title,
        l.id_dir(&c.id).display(),
        l.root.display()
    )
}

impl Live {
    fn start(phase: &'static str, title: String) -> Self {
        Self {
            phase,
            title,
            ..Self::default()
        }
    }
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
    /// The app's own update, as the last click found it (memory only).
    app: Mutex<Option<selfupdate::AppUpdate>>,
    /// The last look in a folder (`Job::Folder`): what it holds and what is still to download; null before one.
    probe: Mutex<Option<Value>>,
    /// `--setup`: progress goes to stdout, one line per step (`said`: the last one).
    cli: AtomicBool,
    said: Mutex<(String, String)>,
    /// The modules that were on at the last settings change (`on_modules`).
    mods: Mutex<Vec<String>>,
    /// A setup asked for while another run was busy: it runs when that one ends.
    again: AtomicBool,
}

fn rt() -> &'static Runtime {
    static R: OnceLock<Runtime> = OnceLock::new();
    R.get_or_init(Runtime::default)
}

use crate::core::unix_ms as now_ms;

/// The folders of the components: the models folder of the settings, and the one of older apps.
fn layout(ctx: &ModuleContext) -> Layout {
    Layout::of(&ctx.data_dir, &ctx.settings.get())
}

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

fn needed(m: &Manifest, c: &Component, st: &State, s: &Settings) -> bool {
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

/// The checks of `bundled_matches`: component, version and folder -> every file's sha256 matched. Hashing 48 MB is
/// done once per run of the app; sizes are looked at every time (a file a virus scanner removed shows at once).
static BUNDLED: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

/// The engine that came with the app (`engine\` next to the exe) is the build `c` names: every file of its
/// `contents` has the manifest's size and sha256. Only then does it count as installed; an older bundle than the
/// manifest is downloaded like any missing engine.
fn bundled_matches(c: &Component, dir: &Path) -> bool {
    let sizes = c
        .contents
        .iter()
        .all(|x| std::fs::metadata(dir.join(&x.name)).is_ok_and(|m| m.len() == x.size));
    if !sizes {
        return false;
    }
    let key = format!("{}@{}@{}", c.id, c.version, dir.display());
    let known = BUNDLED
        .locked()
        .iter()
        .find(|(k, _)| *k == key)
        .map(|k| k.1);
    known.unwrap_or_else(|| {
        let ok = install::verify(c, dir, &AtomicBool::new(false), false).is_ok();
        log::info!(
            "updater: {}: the bundled engine matches the manifest: {ok}",
            c.id
        );
        BUNDLED.locked().push((key, ok));
        ok
    })
}

/// A path outside our folder already serves this component (manual
/// setting, env variable, the development default, the engine shipped with the app, or what the module that
/// uses it answers for its settings key).
fn external_path(c: &Component, l: &Layout, s: &Settings, ask: Ask) -> Option<PathBuf> {
    let (mut core, mut dir_src, _) = engine::resolve_sources(s, None);
    if dev_env("TFL_UPDATER_AUTO").is_some() {
        // Dev hook "behave like a fresh machine": the build PC's default
        // paths do not count, only env, the user's settings and what the app ships.
        let own = |env: &str, set: &Option<String>| {
            std::env::var(env)
                .ok()
                .or_else(|| set.clone())
                .map(PathBuf::from)
        };
        let shipped =
            engine::bundled_dir().filter(|_| own("TFL_ENGINE_DIR", &s.engine_dir).is_none());
        dir_src = if shipped.is_some() {
            PathSource::Bundled
        } else {
            PathSource::Dev
        };
        core.exe = own("TFL_ENGINE_DIR", &s.engine_dir)
            .or(shipped)
            .unwrap_or_default()
            .join("whisper-server.exe");
        core.model = own("TFL_MODEL", &s.model_path).unwrap_or_default();
    }
    let mut first = None;
    for p in &c.provides {
        let path = match p.setting.as_str() {
            "engine_dir" => Some(core.exe.clone()),
            "model_path" => Some(core.model.clone()),
            other => install::setting_path(s, other)
                .filter(|p| p.exists())
                .or_else(|| ask(other)),
        }
        .filter(|f| f.exists() && !l.owns(f))
        .filter(|f| {
            let shipped = p.setting == "engine_dir" && dir_src == PathSource::Bundled;
            !shipped || f.parent().is_some_and(|d| bundled_matches(c, d))
        })?;
        // An engine is shown by its folder, not by its exe.
        let shown = normalize(&if p.setting == "engine_dir" {
            path.parent().map(Path::to_path_buf)?
        } else {
            path
        });
        first.get_or_insert(shown);
    }
    first
}

/// The folder of a model file the user put on this PC (the picker's "On this PC"), resolved here, never
/// taken from the UI. A model the app installed has none: it is deleted, not opened.
fn own_folder(c: &Component, l: &Layout, st: &State, s: &Settings, ask: Ask) -> Option<PathBuf> {
    l.active_dir(st, &c.id).is_none().then_some(())?;
    folder_of(&external_path(c, l, s, ask)?)
}

/// The folder a path is in, or the path itself when it is a folder.
fn folder_of(p: &Path) -> Option<PathBuf> {
    (if p.is_dir() { Some(p) } else { p.parent() }).map(Path::to_path_buf)
}

fn plan(m: &Manifest, st: &State, l: &Layout, s: &Settings, vulkan: bool, ask: Ask) -> Vec<Item> {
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
            } else if c.requires.vulkan && !vulkan {
                // A Vulkan loader is the only requirement a component can have.
                reason = Some(engine::NO_VULKAN.into());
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
                size: c.size(),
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
    /// module components, nothing over `LARGE`. (A module's own switch takes everything: `after_switch`.)
    Auto,
    /// The Setup page's click, `--setup` and "Check and repair": everything that is missing, any size.
    Setup,
}

/// What a run takes. `asked`: a version that failed its self-test is tried
/// again only when the user asked. No download over `LARGE` happens without a click that names it (setup card,
/// model list, or a module's switch that names its size).
fn picked(items: &[Item], take: Take, asked: bool) -> Vec<&Item> {
    items
        .iter()
        .filter(|i| match take {
            Take::Setup => i.state == "missing",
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

/// The `when` of every module component whose module is switched on.
fn on_modules(m: &Manifest, s: &Settings) -> Vec<String> {
    let on = |w: &str| {
        w.strip_prefix("module:")
            .is_some_and(|n| s.module_enabled(n, false))
    };
    m.components
        .iter()
        .filter(|c| on(&c.when))
        .map(|c| c.when.clone())
        .collect()
}

/// A settings change while module components are missing. A module switched on since `before` is the user's
/// consent (its switch names the size): it takes everything missing. Any other change, e.g. after a cancel,
/// is a plain check (nothing over `LARGE`).
fn after_switch(items: &[Item], before: &[String]) -> Option<Job> {
    let mut miss = items
        .iter()
        .filter(|i| i.state == "missing" && i.when.starts_with("module:"));
    let fresh = miss.clone().any(|i| !before.contains(&i.when));
    miss.next()
        .map(|_| if fresh { Job::Setup } else { Job::Check })
}

fn to_install(items: &[Item], take: Take, asked: bool) -> Vec<String> {
    picked(items, take, asked)
        .iter()
        .map(|i| i.id.clone())
        .collect()
}

/// `--setup`: the step as one line for the installer's details view (progress in steps of 5 %).
fn progress_line(l: &Live) -> String {
    match l.phase {
        "downloading" if l.total > 0 => format!("{} {} %", l.title, l.done * 100 / l.total / 5 * 5),
        "testing" => format!("Testing {}", l.title),
        "checking" if !l.title.is_empty() => format!("Looking for {}", l.title),
        _ => l.note.clone().unwrap_or_default(),
    }
}

/// The progress line and the error (each is not said twice in a row).
fn say(l: &Live) {
    let mut said = rt().said.locked();
    let failed = l
        .parts
        .iter()
        .rev()
        .find(|p| p.state == "failed")
        .and_then(|p| p.message.as_ref());
    let error = l.error.as_ref().or(failed).map(|e| format!("Error: {e}"));
    for (line, last) in [(error.unwrap_or_default(), true), (progress_line(l), false)] {
        let seen = if last { &mut said.1 } else { &mut said.0 };
        if !line.is_empty() && *seen != line {
            let _ = writeln!(std::io::stdout(), "{line}");
            *seen = line;
        }
    }
}

fn set_live(ctx: &ModuleContext, force: bool, f: impl FnOnce(&mut Live)) {
    f(&mut rt().live.locked());
    if rt().cli.load(Ordering::Relaxed) {
        say(&rt().live.locked());
    }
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

/// Pipeline idle and, for what touches the speech engine (`engine`), the engine stopped. `interactive`: stop an
/// idle engine. A module's component (refinement) follows its path on its own: only no dictation.
fn swap_allowed(ctx: &ModuleContext, interactive: bool, engine: bool) -> bool {
    let busy = ctx
        .pipeline()
        .is_some_and(|p| p.state() != PipelineState::Idle);
    let running = ctx.engine().filter(|e| e.is_running());
    match swap_rule(
        busy,
        running.as_ref().map(|e| e.is_idle()),
        interactive,
        engine,
    ) {
        Some(stop) => {
            if let Some(e) = running.filter(|_| stop) {
                e.stop();
            }
            true
        }
        None => false,
    }
}

/// The decision of `swap_allowed`: `None` = wait, `Some(stop)` = go (`stop`: the idle engine first).
/// `engine_idle`: `None` = the engine is not running.
fn swap_rule(
    busy: bool,
    engine_idle: Option<bool>,
    interactive: bool,
    touches_engine: bool,
) -> Option<bool> {
    match engine_idle {
        _ if busy => None,
        Some(idle) if touches_engine => (interactive && idle).then_some(true),
        _ => Some(false),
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
    /// Only switch in what is pending.
    Activate,
    /// "Install and restart": the app's own update.
    AppInstall,
    /// "Check and repair": every installed component against the manifest and its self-test; what fails is fetched
    /// again.
    Repair,
    /// "Copy into this folder": what is used where it is, outside the models folder, is copied into it.
    Copy,
    /// Look in a folder for what the user already has. `true`: it becomes the models folder.
    Folder(PathBuf, bool),
}

fn spawn(ctx: &ModuleContext, job: Job) {
    if rt().busy.swap(true, Ordering::AcqRel) {
        // A module switched on during the startup check: its setup is not lost.
        rt().again.fetch_or(job == Job::Setup, Ordering::Relaxed);
        return;
    }
    rt().cancel.store(false, Ordering::Relaxed);
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("updater".into())
        .spawn(move || {
            run(&ctx, job);
            while rt().again.swap(false, Ordering::Relaxed) {
                run(&ctx, Job::Setup);
            }
            rt().busy.store(false, Ordering::Release);
            set_live(&ctx, true, |l| l.phase = "idle");
        });
    if spawned.is_err() {
        rt().busy.store(false, Ordering::Release);
    }
}

fn run(ctx: &ModuleContext, job: Job) {
    if job == Job::AppInstall {
        if let Err(e) = selfupdate::install(ctx) {
            set_live(ctx, true, |x| x.error = Some(e));
        }
        return;
    }
    let l = layout(ctx);
    if job == Job::Repair {
        crate::core::guard::backup_now(&ctx.data_dir); // before anything of this run writes
    }
    if matches!(job, Job::Setup | Job::Repair | Job::Copy) {
        *rt().probe.locked() = None; // what the last look said is settled by this run
    }
    if job != Job::Activate {
        set_live(ctx, true, |x| *x = Live::start("checking", String::new()));
        let (m, src, note) = load_manifest();
        *rt().manifest.locked() = Some((m, src));
        let now = now_ms();
        rt().last_check_ms.store(now, Ordering::Relaxed);
        record_check(&l, now);
        set_live(ctx, false, |x| x.note = note);
    }
    if job == Job::CheckNow {
        // The click only: the app's own update. The engine and the runtime come with app updates.
        *rt().app.locked() = Some(selfupdate::look(ctx));
    }
    let (m, _) = current_manifest();
    if let Job::Folder(dir, apply) = &job {
        folder(ctx, &m, dir, *apply);
        ctx.bus.publish(Event::TrayChanged);
        return;
    }
    if job == Job::Copy {
        copy_in(ctx, &m, &l);
        return;
    }
    let repaired = (job == Job::Repair).then(|| repair(ctx, &m, &l));
    if repaired == Some(None) {
        return;
    }
    let items = plan(
        &m,
        &l.load(),
        &l,
        &ctx.settings.get(),
        vulkan_present(),
        &|k| ctx.resolve_path(k),
    );
    let todo = match &job {
        Job::Activate => Vec::new(),
        Job::Fetch(id) => vec![id.clone()],
        Job::Setup | Job::Repair => to_install(&items, Take::Setup, true),
        _ => to_install(&items, Take::Auto, job != Job::Check),
    };
    let need = m
        .components
        .iter()
        .filter(|c| todo.contains(&c.id))
        .map(Component::size)
        .sum();
    if let Some(e) = space_short(need, crate::core::platform::free_space(&l.root), &l.root) {
        log::warn!("updater: {e}");
        set_live(ctx, true, |x| x.error = Some(e));
        return;
    }
    for c in m.components.iter().filter(|c| todo.contains(&c.id)) {
        set_live(ctx, true, |x| {
            x.phase = "downloading";
            x.title = c.title.clone();
            x.done = 0;
            x.total = c.size();
        });
        match install::prepare(c, &l, &rt().cancel, &mut |done, total| {
            set_live(ctx, false, |x| (x.done, x.total) = (done, total))
        }) {
            Ok(_) => {
                let _ = l.edit(|st| st.pending.insert(c.id.clone(), c.version.clone()));
                rt().has_pending.store(true, Ordering::Relaxed);
                log::info!("updater: {} {} downloaded and unpacked", c.id, c.version);
                let fixed = repaired
                    .as_ref()
                    .and_then(Option::as_ref)
                    .is_some_and(|f| f.contains(&c.title));
                part(ctx, c, if fixed { "repaired" } else { "ok" }, None);
            }
            // The user stopped it: no failure to explain.
            Err(_) if rt().cancel.load(Ordering::Relaxed) => {
                log::info!("updater: {}: cancelled", c.id);
                set_live(ctx, true, |x| x.note = Some("Cancelled.".into()));
                return;
            }
            Err(e) => {
                log::warn!("updater: {}: {e}", c.id);
                part(ctx, c, "failed", Some(failure(c, &l, &e)));
            }
        }
    }
    activate_pending(ctx, &m, &l, job != Job::Check && job != Job::Activate);
    let all_fine = |x: &Live| x.error.is_none() && x.parts.iter().all(|p| p.state != "failed");
    if let Some(Some(fixed)) = repaired.filter(|_| all_fine(&rt().live.locked())) {
        let said = if fixed.is_empty() {
            "Checked: everything is fine.".into()
        } else {
            format!("Repaired: {}.", fixed.join(", "))
        };
        set_live(ctx, true, |x| x.note = Some(said));
    }
    if matches!(job, Job::Setup | Job::CheckNow | Job::Repair) {
        log::info!("updater: done");
        ctx.bus.publish(Event::TrayChanged); // the tray's setup entry goes or stays
    }
}

/// Room for a download over `LARGE`: the sentence when `free` is known and short. A free size the system could
/// not tell never blocks.
fn space_short(need: u64, free: Option<u64>, dir: &Path) -> Option<String> {
    let free = free.filter(|f| need > LARGE && *f < need)?;
    let gb = |b: u64| format!("{:.1} GB", b as f64 / 1e9);
    let drive = dir.components().next().map_or_else(String::new, |c| {
        c.as_os_str().to_string_lossy().into_owned()
    });
    Some(format!(
        "Needs about {}, {} free on {drive}. Choose another folder under Storage.",
        gb(need),
        gb(free)
    ))
}

/// "Check and repair": every installed component against the manifest (size and sha256 of its files) and its
/// self-test. What fails is forgotten (a folder of ours is deleted, a file of the user's stays) and the run downloads
/// it again. Returns what was fetched again, `None` when stopped.
fn repair(ctx: &ModuleContext, m: &Manifest, l: &Layout) -> Option<Vec<String>> {
    if !swap_allowed(ctx, true, true) {
        set_live(ctx, true, |x| {
            x.error = Some("Dictation is running; try again when it is done.".into())
        });
        return None;
    }
    let mut fixed = Vec::new();
    BUNDLED.locked().clear(); // the shipped engine is hashed again
    for c in &m.components {
        let Some(dir) = l.active_dir(&l.load(), &c.id) else {
            continue;
        };
        set_live(ctx, true, |x| {
            x.phase = "testing";
            x.title = c.title.clone();
        });
        let model = |key: &str| model_for_test(ctx, m, l, key);
        let test = |key: &str| match model(key) {
            Some(_) => install::run_test(c, &dir, &model, &ctx.data_dir.join("logs")),
            None => Ok(()), // nothing to test it with yet
        };
        let r = install::verify(c, &dir, &rt().cancel, true)
            .and_then(|()| install::needs_model(c).map_or(Ok(()), test));
        match r {
            Ok(()) => {
                log::info!(
                    "updater: {}: checked ({}), files and self-test ok",
                    c.id,
                    dir.display()
                );
                part(ctx, c, "ok", None);
            }
            Err(_) if rt().cancel.load(Ordering::Relaxed) => return None,
            Err(e) => {
                log::warn!(
                    "updater: {}: failed the check ({e}); fetching it again",
                    c.id
                );
                let _ = install::discard(l, &c.id);
                fixed.push(c.title.clone());
            }
        }
    }
    Some(fixed)
}

/// Look in `dir`; the table of what is there waits in `rt().probe`. `apply`: `dir` becomes the models folder (empty: the
/// default one); what the probe found is used in place, what is installed elsewhere stays in use there. Downloads: Setup.
fn folder(ctx: &ModuleContext, m: &Manifest, dir: &Path, apply: bool) {
    let fail = |e: String| set_live(ctx, true, |x| x.error = Some(e));
    *rt().probe.locked() = None; // a failed look leaves no answer of an older one
    let default = Layout::new(&ctx.data_dir).root;
    let dir = if dir.as_os_str().is_empty() {
        default.clone()
    } else {
        dir.to_path_buf()
    };
    if normalize(&dir) != default && normalize(&dir).starts_with(normalize(&ctx.data_dir)) {
        return fail("Choose a folder outside the data folder of this app: removing the app data would delete it.".into());
    }
    if let Err(e) = probe::check_local(&dir) {
        return fail(e);
    }
    if apply {
        // The installer's default folder does not exist yet.
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return fail(crate::core::errors::io_message(
                &dir.display().to_string(),
                &e,
            ));
        }
    }
    let look = |t: &str| {
        set_live(ctx, false, |x| {
            (x.phase, x.title) = ("checking", t.to_string())
        })
    };
    let found = match probe::find(&m.components, &dir, &rt().cancel, &mut |t| look(t)) {
        Ok(f) => f,
        Err(e) => return fail(e),
    };
    set_live(ctx, true, |x| {
        x.phase = "idle";
        x.title.clear();
        x.note = (!found.is_empty()).then(|| format!("Found {} existing file(s).", found.len()));
    });
    let (before, s) = (layout(ctx), ctx.settings.get());
    let rows = rows(m, &before.load(), &before, &before.at(&dir), &s, &found);
    if apply {
        let value = (dir != default).then(|| dir.display().to_string());
        if let Err(e) = ctx
            .settings
            .edit_module(NAME, |_| Ok(((), json!({ "models_dir": value }))))
        {
            return fail(e);
        }
        let l = layout(ctx);
        let _ = l.edit(|st| {
            for c in &m.components {
                let here = before.active_dir(st, &c.id);
                if here.as_ref().is_some_and(|p| p.starts_with(&l.root)) {
                    let version = st.active.get(&c.id).map(|a| a.version.as_str());
                    if version.and_then(|v| l.checked_dir(&c.id, v)).is_some() {
                        st.found.remove(&c.id);
                    }
                    continue;
                }
                let hit = found
                    .iter()
                    .find(|(id, _)| *id == c.id)
                    .map(|(_, p)| p.clone());
                if hit.is_some() {
                    let version = c.version.clone();
                    st.active.insert(c.id.clone(), install::Active { version });
                }
                match hit.or_else(|| here.map(|p| place(c, st, p))) {
                    Some(p) => st.found.insert(c.id.clone(), p.display().to_string()),
                    None => st.active.remove(&c.id).and(st.found.remove(&c.id)),
                };
            }
            // A model of the folder serves the setting when the one in use is not there: the first found in the
            // manifest's order, so `--setup` leaves a model selected (the user's pick, if there, stays).
            for c in &m.components {
                let Some(key) = c.group() else { continue };
                let has = |st: &State, o: &Component| l.active_dir(st, &o.id).is_some();
                let served = m
                    .components
                    .iter()
                    .any(|o| o.group() == Some(key) && chosen(m, st, o) && has(st, o));
                if !served && has(st, c) && found.iter().any(|(id, _)| *id == c.id) {
                    st.chosen.insert(key.to_string(), c.id.clone());
                }
            }
        });
        ctx.bus.publish(Event::SettingsChanged); // windows that show the engine facts read them again
    }
    *rt().probe.locked() =
        Some(json!({ "dir": dir.display().to_string(), "apply": apply, "rows": rows }));
}

/// Where `c` is inside `dir`: its file (a model) or folder, as found or as installed.
fn place(c: &Component, st: &State, dir: PathBuf) -> PathBuf {
    let file = c.provides.first().map(|p| &p.path);
    file.filter(|p| !p.is_empty() && !st.found.contains_key(&c.id))
        .map_or_else(|| dir.clone(), |p| dir.join(p))
}

/// The probe table of `at.root`, a row per needed or found component: `installed` (active inside it), `found`, `kept`
/// (installed in `cur`, the folder used until now, stays in use there), `download` (`new`: its kind subfolder is created).
fn rows(
    m: &Manifest,
    st: &State,
    cur: &Layout,
    at: &Layout,
    s: &Settings,
    found: &[(String, PathBuf)],
) -> Vec<Value> {
    m.components
        .iter()
        .filter_map(|c| {
            let hit = found.iter().find(|(id, _)| *id == c.id);
            if hit.is_none() && !needed(m, c, st, s) {
                return None;
            }
            let (state, path, new) = match (cur.active_dir(st, &c.id), hit) {
                (Some(d), _) if d.starts_with(&at.root) => ("installed", place(c, st, d), false),
                (_, Some((_, p))) => ("found", p.clone(), false),
                (Some(d), _) => ("kept", place(c, st, d), false),
                _ => {
                    let new = !at.id_dir(&c.id).parent().is_some_and(Path::exists);
                    ("download", at.version_dir(&c.id, &c.version), new)
                }
            };
            Some(json!({ "name": c.choice.as_ref().map_or(format!("{} {}", c.title, c.version), |x| x.name.clone()), "state": state, "path": path.display().to_string(), "size": c.size(), "new": new }))
        })
        .collect()
}

/// "Copy into this folder": what is used where it is outside the models folder is copied into it, checked against the
/// manifest and switched to like a download. The old files are never touched.
fn copy_in(ctx: &ModuleContext, m: &Manifest, l: &Layout) {
    let found = l.load().found;
    for c in &m.components {
        let src = match found.get(&c.id) {
            Some(p) if !Path::new(p).starts_with(&l.root) => PathBuf::from(p),
            _ => continue,
        };
        set_live(ctx, true, |x| {
            (x.phase, x.title, x.done, x.total) = ("downloading", c.title.clone(), 0, c.size())
        });
        let dir = l.version_dir(&c.id, &c.version);
        match copy_one(c, &src, l, &dir)
            .and_then(|()| l.edit(|st| st.pending.insert(c.id.clone(), c.version.clone())))
        {
            Ok(_) => log::info!(
                "updater: {}: copied {} -> {}",
                c.id,
                src.display(),
                dir.display()
            ),
            Err(e) => part(ctx, c, "failed", Some(format!("{}: {e}", c.title))),
        }
    }
    activate_pending(ctx, m, l, true);
}

/// The files of `c` from `src` into `dir`, through a staging folder.
fn copy_one(c: &Component, src: &Path, l: &Layout, dir: &Path) -> Result<(), String> {
    if dir.is_dir() {
        return Ok(()); // a copy that waits for its model
    }
    let staging = l.id_dir(&c.id).join(format!("{}.staging", c.version));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let mut names = c
        .files
        .iter()
        .filter_map(|f| f.name.as_ref())
        .chain(c.contents.iter().map(|x| &x.name));
    let r = names
        .try_for_each(|n| {
            let from = if src.is_file() {
                src.to_path_buf()
            } else {
                src.join(n)
            };
            std::fs::copy(&from, staging.join(n))
                .map(drop)
                .map_err(|e| format!("{}: {e}", from.display()))
        })
        .and_then(|()| install::verify(c, &staging, &rt().cancel, true))
        .and_then(|()| std::fs::rename(&staging, dir).map_err(|e| e.to_string()));
    if r.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    r
}

/// `--find-models [--dir <folder>]` (the installer, hidden): one line `<model>|<folder>` for the best place that
/// holds a speech model of the manifest, or nothing. Only paths and model names. Always exit 0; 3 s at most.
pub fn find_models_cli(args: &[String]) -> i32 {
    const SECS: u64 = 3;
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(SECS));
        flag.store(true, Ordering::Relaxed);
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(SECS);
    let models: Vec<_> = current_manifest()
        .0
        .components
        .into_iter()
        .filter(|c| c.available && c.group() == Some("model_path"))
        .collect();
    let dir = args
        .iter()
        .position(|a| a == "--dir")
        .and_then(|i| args.get(i + 1));
    let places = match dir.map(|d| d.trim()).filter(|d| !d.is_empty()) {
        Some(d) => vec![PathBuf::from(d)],
        None => {
            let env = |k| std::env::var_os(k).map(PathBuf::from).unwrap_or_default();
            let drives = crate::core::platform::fixed_drives();
            probe::places(&env("LOCALAPPDATA"), &env("USERPROFILE"), &drives)
        }
    };
    if let Some(f) = probe::find_models(&models, &places, until, &cancel) {
        let _ = writeln!(std::io::stdout(), "{}|{}", f.model, f.dir.display());
    }
    0
}

/// `--setup [--dir <folder>]`, run by the installer without a window: the models folder if one is given, then
/// everything that is missing, one line per step on stdout. Exit code 0: setup is complete. It never writes
/// settings.json except the one setting it changed (`setup_in`).
pub fn setup_cli(args: &[String]) -> i32 {
    let data = crate::core::data_dir();
    crate::core::logging::init(&data.join("logs"));
    log::info!("updater: --setup {}", args.join(" "));
    let dir = args
        .iter()
        .position(|a| a == "--dir")
        .and_then(|i| args.get(i + 1))
        .map(|d| d.trim())
        .filter(|d| !d.is_empty());
    let Some(ctx) = setup_in(&data, |ctx| {
        rt().cli.store(true, Ordering::Relaxed);
        if let Some(d) = dir {
            run(ctx, Job::Folder(PathBuf::from(d), true));
        }
        run(ctx, Job::Setup);
    }) else {
        let _ = writeln!(
            std::io::stdout(),
            "Close Trispr Flow Lite or choose the folder in Setup."
        );
        return 1;
    };
    let (m, _) = current_manifest();
    let l = layout(&ctx);
    let items = plan(
        &m,
        &l.load(),
        &l,
        &ctx.settings.get(),
        vulkan_present(),
        &|_| None,
    );
    let todo = items.iter().filter(|i| incomplete(i)).count();
    let _ = writeln!(
        std::io::stdout(),
        "{}",
        if todo == 0 {
            "Setup complete."
        } else {
            "Setup is not complete. The app finishes it from its Setup page."
        }
    );
    i32::from(todo > 0)
}

/// The settings side of `--setup`, in the data folder `data`: back it up, refuse while the app runs (its memory would
/// overwrite what is written here at its next save: `None`), else run `jobs` on a context whose settings are read
/// from the file and never written, and then write only `modules.updater.models_dir`, and only when the jobs changed
/// it. Defaults never go over an existing file.
fn setup_in(data: &Path, jobs: impl FnOnce(&ModuleContext)) -> Option<ModuleContext> {
    crate::core::guard::backup_now(data);
    if crate::core::guard::app_running(data) {
        log::warn!("updater: --setup: the app is running; settings.json is not touched");
        return None;
    }
    let file = data.join("settings.json");
    let ctx = ModuleContext {
        app: None,
        settings: Arc::new(SettingsStore::read_only(&file)),
        bus: Arc::new(EventBus::default()),
        data_dir: data.to_path_buf(),
    };
    let before = models_dir(&ctx.settings.get());
    jobs(&ctx);
    let after = models_dir(&ctx.settings.get());
    if after != before {
        let value = after.map_or(Value::Null, |p| json!(p.display().to_string()));
        let patch = json!({ "modules": { NAME: { "models_dir": value } } });
        if let Err(e) = crate::core::settings::patch_file(&file, &patch) {
            log::warn!("updater: --setup: the models folder was not saved: {e}");
        }
    }
    Some(ctx)
}

/// Something the app cannot work without (or that a module which is on needs) is missing or broke.
fn incomplete(i: &Item) -> bool {
    matches!(
        i.state,
        "missing" | "pending" | "failed" | "unavailable" | "blocked"
    )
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
    let mut switched = Vec::new();
    for c in &m.components {
        let st = l.load();
        if st.pending.get(&c.id) != Some(&c.version) {
            continue;
        }
        // A downloaded model nobody picked touches nothing that runs: no wait.
        let need = needed(m, c, &st, &ctx.settings.get());
        // A module component (refinement runtime, model) never waits for the speech engine, only for no dictation.
        if need && !swap_allowed(ctx, interactive, !c.when.starts_with("module:")) {
            log::info!(
                "updater: {} {} waits until dictation is idle",
                c.id,
                c.version
            );
            // Others may still go (a module component does not wait for the engine).
            continue;
        }
        let dir = l.version_dir(&c.id, &c.version);
        let model = |key: &str| model_for_test(ctx, m, l, key);
        // No model yet is not a failure of this version: it stays pending
        // and is tested when a model arrives (a later run or download).
        if install::needs_model(c).is_some_and(|key| model(key).is_none()) {
            set_live(ctx, true, |x| {
                x.note = Some(format!("{} waits for its model.", c.title))
            });
            continue;
        }
        set_live(ctx, true, |x| {
            x.phase = "testing";
            x.title = c.title.clone();
        });
        if let Err(e) = install::test(c, &dir, &model, &ctx.data_dir.join("logs")) {
            let _ = l.edit(|st| {
                st.pending.remove(&c.id);
                st.failed.insert(c.id.clone(), c.version.clone());
            });
            part(ctx, c, "failed", Some(format!("{}: {e}", c.title)));
            continue;
        }
        // A failed switch keeps the version pending: tried again when idle.
        match install::activate(c, l, &ctx.settings, need) {
            Ok(kept) if !kept.is_empty() => set_live(ctx, true, |x| {
                x.note = Some(format!(
                    "{} installed; your own path for {} was kept.",
                    c.title,
                    kept.join(", ")
                ))
            }),
            Ok(_) => {}
            Err(e) => part(ctx, c, "failed", Some(format!("{}: {e}", c.title))),
        }
        if !l.load().pending.contains_key(&c.id) {
            switched.push(c.when.starts_with("module:"));
        }
    }
    rt().has_pending
        .store(!l.load().pending.is_empty(), Ordering::Relaxed);
    if !switched.is_empty() {
        // The tray's setup entry goes; a running module server follows its new path.
        ctx.bus.publish(Event::TrayChanged);
        if switched.contains(&true) {
            ctx.bus.publish(Event::SettingsChanged);
        }
    }
}

/// The model a self-test runs with for the setting `key`: the user's own file
/// (a dead path would fail the test), else an installed one (the picked one
/// first), else what the module or the core finds (env, dev default).
fn model_for_test(ctx: &ModuleContext, m: &Manifest, l: &Layout, key: &str) -> Option<PathBuf> {
    let s = ctx.settings.get();
    let own = install::setting_path(&s, key).filter(|p| p.is_file());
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
    let l = layout(ctx);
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
    let l = layout(ctx);
    let st = l.load();
    let s = ctx.settings.get();
    let (m, _) = current_manifest();
    let items = plan(&m, &st, &l, &s, vulkan_present(), &|k| ctx.resolve_path(k));
    let live = rt().live.locked().clone();
    let broken = crate::core::engine::check_paths(&crate::core::engine::resolve_paths_with(
        &s,
        ctx.bus.stages(),
    ))
    .is_err();
    // Setup is incomplete while the engine or the speech model is missing or broken, and (refinement on) its runtime
    // or model.
    let setup: Vec<&Item> = items.iter().filter(|i| incomplete(i)).collect();
    let setup_needed = broken || !setup.is_empty();
    let setup_size: u64 = picked(&items, Take::Setup, false)
        .iter()
        .map(|i| i.size)
        .sum();
    let line = status_line(&live, setup_needed, &setup, &items);
    let probe = rt().probe.locked().clone();
    json!({
        "line": line,
        // The error names the Visual C++ runtime: the setup and storage cards offer "Get the runtime".
        "runtime_missing": live.error.iter().chain(live.parts.iter().filter_map(|p| p.message.as_ref())).any(|e| engine::runtime_missing(e)),
        "busy": rt().busy.load(Ordering::Relaxed),
        "live": live,
        "setup_needed": setup_needed,
        "models_dir": l.root.display().to_string(),
        "models_default": models_dir(&s).is_none(),
        "log_dir": ctx.data_dir.join("logs"),
        "probe": probe,
        "setup_ready": setup_needed && !setup.is_empty() && setup.iter().all(|i| i.state == "missing" || i.state == "pending"),
        "setup_size": setup_size,
        // What the setup card names: only what is missing ("Speech engine", not "engine and model").
        "setup_names": picked(&items, Take::Setup, false).iter().map(|i| &i.title).collect::<Vec<_>>(),
        "models": models(&m, &st, &l, &s, &|k| ctx.resolve_path(k)),
        "components": items,
        "app": &*rt().app.locked(),
        "version": env!("CARGO_PKG_VERSION"),
        "show": rt().shown_ms.load(Ordering::Relaxed),
    })
}

/// The model picker of the Engine section, one entry per choice. `here`:
/// installed by us, or (the default only) a file of the user's or the
/// development default serves it. `own`: the user's file in the setting
/// (Advanced), which wins over any choice.
fn models(m: &Manifest, st: &State, l: &Layout, s: &Settings, ask: Ask) -> Vec<Value> {
    let v = serde_json::to_value(s).unwrap_or(Value::Null);
    m.components
        .iter()
        .filter_map(|c| {
            let (key, pick) = (c.group()?, c.choice.as_ref()?);
            let first = m.components.iter().find(|o| o.group() == Some(key))?.id == c.id;
            let own = install::get_path(&v, key)
                .and_then(Value::as_str)
                .map(|p| Path::new(p.trim()))
                .filter(|p| p.is_file() && !l.owns(p))
                .map(|p| p.display().to_string());
            let installed = l.active_dir(st, &c.id).is_some();
            Some(json!({
                "id": c.id, "group": key, "name": pick.name, "note": pick.note, "title": c.title,
                "size": c.size(),
                "page": source_page(&c.files[0].url), "when": c.when, "available": c.available, "default": first,
                "installed": installed, "here": installed || (first && external_path(c, l, s, ask).is_some()),
                "used": chosen(m, st, c), "own": own, "found": st.found.contains_key(&c.id),
            }))
        })
        .collect()
}

/// The page that shows a download (size, checksum): a Hugging Face `resolve`
/// link becomes its `blob` page, so a click does not start a browser download.
fn source_page(url: &str) -> String {
    url.strip_prefix("https://huggingface.co/").map_or_else(
        || url.to_string(),
        |rest| {
            format!(
                "https://huggingface.co/{}",
                rest.replacen("/resolve/", "/blob/", 1)
            )
        },
    )
}

/// "Use" in the model picker: remember the pick and fill the setting at once
/// (the user's own file stays, `apply_settings`). The default may always be
/// picked; another model only once it is installed. Nothing is downloaded.
/// It takes effect with the next dictation: an idle engine is stopped now,
/// and during a dictation nothing is saved (the live text and the final text
/// of one dictation must come from one model).
fn pick_model(ctx: &ModuleContext, id: &str) -> Result<(), String> {
    let l = layout(ctx);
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
            let ours = install::setting_path(&ctx.settings.get(), key);
            if ours.is_some_and(|p| l.owns(&p)) {
                ctx.settings
                    .update(&install::patch_for(key, Value::Null), |s| s.check_modules())?;
            }
        }
    }
    // Windows that show the model in use (Engine facts) read it again.
    ctx.bus.publish(Event::SettingsChanged);
    Ok(())
}

/// A swap of what fills `key` may happen now: the speech engine is stopped for its model (an idle one at
/// once); refinement needs no engine stop (its server follows the path), only no dictation.
fn may_swap(ctx: &ModuleContext, key: &str) -> Result<(), String> {
    swap_allowed(ctx, true, key == "model_path")
        .then_some(())
        .ok_or_else(|| "Dictation is running; try again when it is done.".into())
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
        if setup.is_empty() {
            return "Speech engine or model files are missing or damaged. Use Check and repair."
                .into();
        }
        let what: Vec<&str> = setup.iter().map(|i| i.title.as_str()).collect();
        return format!("Setup needed: {} not installed.", what.join(" and "));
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
    let l = layout(ctx);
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
        *rt().mods.locked() = on_modules(&current_manifest().0, &ctx.settings.get());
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
                let l = layout(ctx);
                let st = l.load();
                let s = ctx.settings.get();
                let (m, _) = current_manifest();
                let items = plan(&m, &st, &l, &s, vulkan_present(), &|k| ctx.resolve_path(k));
                let before = std::mem::replace(&mut *rt().mods.locked(), on_modules(&m, &s));
                if let Some(job) = after_switch(&items, &before) {
                    spawn(ctx, job);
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
        let l = layout(ctx);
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
            // The tray: open the settings at Updates, then check there.
            "show" => {
                rt().shown_ms.store(now_ms(), Ordering::Relaxed);
                if let Some(app) = &ctx.app {
                    crate::app::open_settings_window(app);
                }
                spawn(ctx, Job::CheckNow)
            }
            // The setup card's click; the tray's also opens the settings, where the card shows progress and errors.
            "setup" => {
                if let (Some(app), true) = (&ctx.app, args["open"] == true) {
                    crate::app::open_settings_window(app);
                }
                spawn(ctx, Job::Setup)
            }
            "app_install" => spawn(ctx, Job::AppInstall),
            // The Visual C++ runtime: the browser opens Microsoft's page; nothing is downloaded or run here.
            "runtime" => crate::core::platform::open_url(engine::VC_RUNTIME_URL)?,
            "repair" => spawn(ctx, Job::Repair),
            "copy" => spawn(ctx, Job::Copy),
            // A folder to look in (`look`, nothing changes; an empty path clears the answer) or to use (`folder`).
            "look" | "folder" => {
                let dir = args.get("dir").and_then(Value::as_str).map(|d| d.trim());
                if method == "look" && dir == Some("") {
                    *rt().probe.locked() = None;
                } else {
                    let dir = dir.ok_or("a folder is needed")?;
                    if rt().busy.load(Ordering::Relaxed) {
                        return Err("Wait until the running download is finished.".into());
                    }
                    spawn(ctx, Job::Folder(PathBuf::from(dir), method == "folder"));
                }
            }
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
                let inside = |p: &Path| {
                    l.id_dirs(id)
                        .iter()
                        .any(|d| normalize(p).starts_with(normalize(d)))
                };
                let set = install::setting_path(&ctx.settings.get(), key);
                let used = set.is_some_and(|p| inside(&p))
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
            // About, Legal: the two licence files of the repository, by name (no free URL).
            "doc" => {
                let f = args.get("file").and_then(Value::as_str);
                let f = f.filter(|f| ["LICENSE", "THIRD_PARTY_NOTICES.md"].contains(f));
                let f = f.ok_or("unknown document")?;
                crate::core::platform::open_url(&format!(
                    "https://github.com/Trissilein/Trispr_Flow_Lite/blob/main/{f}"
                ))?;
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
    fn resolve_path(&self, ctx: &ModuleContext, key: &str) -> Option<PathBuf> {
        let l = layout(ctx);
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

    fn tray_items(&self, ctx: &ModuleContext) -> Vec<super::TrayItem> {
        // While setup is incomplete the tray offers it: the one thing that makes dictation work.
        let s = if ctx.app.is_some() {
            status(ctx)
        } else {
            Value::Null
        };
        let names: Vec<String> = s["setup_names"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_lowercase))
            .collect();
        let size = s["setup_size"].as_u64().unwrap_or(0) as f64;
        let size = if size >= 1e9 {
            format!("{:.1} GB", size / 1e9)
        } else {
            format!("{} MB", (size / 1e6).round().max(1.0))
        };
        let setup = (s["setup_ready"] == true).then(|| super::TrayItem {
            label: format!("Download {} ({size})", names.join(" and ")),
            checked: None,
            method: "setup".into(),
            args: json!({ "open": true }),
        });
        setup
            .into_iter()
            .chain([super::TrayItem {
                label: "Check for updates".into(),
                checked: None,
                method: "show".into(),
                args: Value::Null,
            }])
            .collect()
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
    fn a_module_switch_takes_everything_other_changes_do_not() {
        let items = [item("refine-model", "missing", "module:refinement")];
        let on = vec!["module:refinement".to_string()];
        assert!(after_switch(&items, &[]) == Some(Job::Setup));
        assert!(after_switch(&items, &on) == Some(Job::Check));
        assert!(after_switch(&[item("m", "current", "module:refinement")], &[]).is_none());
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
        // Over 200 MB: never on its own, also not for a module (the model list's Download does it).
        let mut big = item("refine-model", "missing", "module:refinement");
        big.size = 2_740_937_888;
        assert!(to_install(std::slice::from_ref(&big), Take::Auto, true).is_empty());
        assert_eq!(
            to_install(&items, Take::Setup, true),
            vec!["model", "llama"],
            "setup: everything that is missing and needed"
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
                "missing",
                "engine pack is published, not installed"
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
        assert_eq!(e.reason.as_deref(), Some(engine::NO_VULKAN));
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
        // Only a folder holding the exact build the manifest names is a "tested build".
        let sum = fetch::sha256_file(&tested.join("whisper-server.exe"), &AtomicBool::new(false));
        if sum.is_ok_and(|s| {
            embedded()
                .components
                .iter()
                .any(|c| c.contents.iter().any(|x| x.sha256 == s))
        }) {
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
        std::fs::write(l.state_file(), br#"{"active": {"whisper-vulkan": {"vers"#).unwrap();
        reconcile(&ctx(&d));
        assert!(
            dir.join("whisper-server.exe").is_file(),
            "installed version deleted"
        );
        assert!(
            l.state_file().with_extension("json.bad").is_file(),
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
        let todo: Vec<String> = [Take::Auto, Take::Setup]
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
        assert!(l.load().chosen.is_empty() && !l.id_dir("whisper-model-tiny").exists());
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
        let e2b = fake_model(&l, &mut st, "refine-model-gemma-4-e2b");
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
            .command(&c, "use", json!({"id": "refine-model-gemma-4-e2b"}))
            .unwrap();
        assert_eq!(Updater.resolve_path(&c, key), Some(e2b));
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
        fake_model(&l, &mut st, "refine-model-gemma-4-e2b");
        st.active.clear();
        st.pending
            .insert("refine-model-gemma-4-e2b".into(), "1".into());
        l.save(&st).unwrap();
        let m = embedded();
        activate_pending(&c, &m, &l, true);
        assert_eq!(l.load().active["refine-model-gemma-4-e2b"].version, "1");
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
            .command(&c, "use", json!({"id": "refine-model-gemma-4-e2b"}))
            .unwrap();
        let v = serde_json::to_value(c.settings.get()).unwrap();
        let set = install::get_path(&v, "modules.refinement.model_path").cloned();
        assert_eq!(set, Some(json!(own.display().to_string())));
        let e = model_entry(&c, "refine-model-gemma-4-e2b");
        assert_eq!(
            (e["used"].clone(), e["own"].clone()),
            (json!(true), json!(own.display().to_string()))
        );
        assert_eq!(
            e["page"],
            "https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf/blob/675cff42a74c774d6cb76f76d8eacb49b48c9b93/gemma-4-E2B_q4_0-it.gguf"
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
        // A take is refused without an engine: this one has files (never started) to get past that check.
        let fake = d.join("fake-engine");
        std::fs::create_dir_all(&fake).unwrap();
        std::fs::write(fake.join("whisper-server.exe"), b"").unwrap();
        std::fs::write(fake.join("m.bin"), b"").unwrap();
        let mut c = ctx(d);
        c.settings = Arc::new(SettingsStore::in_memory(Settings {
            engine_dir: Some(fake.display().to_string()),
            model_path: Some(fake.join("m.bin").display().to_string()),
            ..Settings::default()
        }));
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
            paste: Arc::new(|_| Ok(crate::core::paste::Delivery::Pasted(None))),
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

    /// No download over 200 MB without a click that names it: the setup card's click takes exactly what its
    /// number sums up, a check nothing big, and the status carries the same sum.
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
        assert_eq!(
            ids(Take::Setup),
            vec!["model", "engine", "refine-model", "llama"]
        );
        assert_eq!(ids(Take::Auto), vec!["llama"]);
        let sum = picked(&items, Take::Setup, true)
            .iter()
            .map(|i| i.size)
            .sum::<u64>();
        assert_eq!(sum, 4_375_937_888, "the card says this and takes this");
        let d = fetch::tests::tmp("sums");
        let s = Updater
            .command(&refine_ctx(&d), "status", Value::Null)
            .unwrap();
        // Where the build PC serves the model itself, no setup is listed.
        if s["setup_needed"] == true {
            assert!(s["setup_size"].as_u64().unwrap() < 4_500_000_000);
        }
        assert!(s.get("consent_size").is_none() && s.get("versions").is_none());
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
        // Not failed. (`rt().live.error` is global and set by tests running in parallel, so not checked here.)
        assert!(st.failed.is_empty(), "not failed: {:?}", st.failed);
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
        let pending = mk(&sha("refine-model-gemma-4-e2b"));
        l.edit(|st| {
            st.pending
                .insert("refine-model-gemma-4-e2b".into(), "1".into())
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
        let two = fake_model(&l, &mut st, "refine-model-gemma-4-e2b");
        let c = refine_ctx(&d);
        let del = |c: &ModuleContext| {
            Updater.command(c, "delete", json!({"id": "refine-model-gemma-4-e2b"}))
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
        assert!(l.load().active.contains_key("refine-model-gemma-4-e2b"));
        drop(held);
        del(&c).unwrap();
        assert!(!two.exists() && !l.load().active.contains_key("refine-model-gemma-4-e2b"));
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
        let id = l.id_dir("whisper-vulkan");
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
        let linked = l.id_dir("other");
        std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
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
        fake_model(&l, &mut st, "refine-model-gemma-4-e2b");
        let c = core_ctx(&d);
        let p = c.pipeline().unwrap();
        p.start_take();
        wait_for_state(&c, false);
        let e = Updater
            .command(&c, "use", json!({"id": "refine-model-gemma-4-e2b"}))
            .unwrap_err();
        assert!(e.contains("Dictation is running"), "{e}");
        p.cancel_take();
        wait_for_state(&c, true);
        Updater
            .command(&c, "use", json!({"id": "refine-model-gemma-4-e2b"}))
            .unwrap();
        assert!(l
            .load()
            .chosen
            .values()
            .any(|v| v == "refine-model-gemma-4-e2b"));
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

    /// state.json files of 0.4.0 (one version), of 0.2.0 (`previous`, `opt_in`, `last_sequence`) and of 0.7.0 to
    /// 0.7.2 (a runtime version picked by hand) load as they are. A version picked by hand is ignored: the
    /// build of the manifest is due, and the other version folders stay on disk.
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
            std::fs::write(l.state_file(), text).unwrap();
            let (st, rebuilt) = l.load_checked();
            assert!(
                !rebuilt && !l.state_file().with_extension("json.bad").exists(),
                "{name}"
            );
            assert_eq!(st.active[LLAMA].version, "b12569", "{name}");
            assert!(st.last_check_ms > 0, "{name}");
            reconcile(&ctx(&d));
            assert_eq!(
                install::tests::versions(&l, LLAMA),
                ["b12500", "b12569"],
                "{name}"
            );
        }
    }

    /// Old state of 0.7.0 to 0.7.2: version b12671 picked by hand and in use, the manifest's b12569 not the active
    /// one. The runtime follows the manifest again (an update is due), and nothing is deleted.
    #[test]
    fn a_version_picked_by_hand_falls_back_to_the_manifest_build() {
        let d = fetch::tests::tmp("state-picked");
        let l = Layout::new(&d);
        for v in ["b12569", "b12671"] {
            fake_version(&l, v);
        }
        std::fs::write(l.state_file(), include_str!("fixtures/state-picked.json")).unwrap();
        let (st, rebuilt) = l.load_checked();
        assert!(!rebuilt && !l.state_file().with_extension("json.bad").exists());
        assert_eq!(st.active[LLAMA].version, "b12671");
        let mut s = Settings::default();
        s.modules
            .insert("refinement".into(), json!({"enabled": true}));
        let m = embedded();
        let due = |st: &State| {
            plan(&m, st, &l, &s, true, &|_| None)
                .into_iter()
                .find(|i| i.id == LLAMA)
                .unwrap()
        };
        assert_eq!(due(&st).state, "update", "the pick no longer holds");
        // The run takes the manifest build: it is on disk and tested, so it is switched in without a download.
        l.edit(|st| st.pending.insert(LLAMA.into(), "b12569".into()))
            .unwrap();
        let c = refine_ctx(&d);
        let model = d.join("m.gguf");
        std::fs::write(&model, b"gguf").unwrap();
        c.settings
            .update(
                &json!({"modules": {"refinement": {"model_path": model}}}),
                |_| Ok(()),
            )
            .unwrap();
        activate_pending(&c, &m, &l, true);
        let st = l.load();
        assert_eq!(st.active[LLAMA].version, "b12569");
        assert_eq!(due(&st).state, "current");
        assert_eq!(
            install::tests::versions(&l, LLAMA),
            ["b12569", "b12671"],
            "the other folder stays"
        );
        assert_eq!(
            Updater.resolve_path(&c, "modules.refinement.server_dir"),
            Some(l.version_dir(LLAMA, "b12569"))
        );
    }

    fn user_model(dir: &Path, rel: &str, body: &[u8]) -> PathBuf {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
        p
    }

    /// A speech model of this test: `body` in a file called `model.bin`.
    fn model_component(id: &str, body: &[u8]) -> Component {
        let mut c = manifest::tests::component(
            id,
            "1",
            "https://x/m.bin",
            body.len() as u64,
            &fetch::tests::sha(body),
        );
        c.provides = vec![manifest::Provide {
            setting: "modules.test.model_path".into(),
            path: "model.bin".into(),
        }];
        c
    }

    /// Components of an app before the per-kind folders (`<data>\components\<id>\<version>`) keep working without
    /// a download: the state, the folder and the answer of `resolve_path` are the old ones.
    #[test]
    fn components_of_older_apps_stay_in_use() {
        let d = fetch::tests::tmp("legacy");
        let old = d.join("components");
        let dir = old.join(LLAMA).join("b12569");
        std::fs::create_dir_all(&dir).unwrap();
        for f in [".tfl-tested", "llama-server.exe"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        std::fs::write(
            old.join("state.json"),
            include_str!("fixtures/state-0.4.0.json"),
        )
        .unwrap();
        let c = refine_ctx(&d);
        assert_eq!(layout(&c).version_dir(LLAMA, "b12569"), dir);
        assert_eq!(
            layout(&c).active_dir(&layout(&c).load(), LLAMA),
            Some(dir.clone())
        );
        assert_eq!(
            Updater.resolve_path(&c, "modules.refinement.server_dir"),
            Some(dir.clone())
        );
        let (m, l) = (embedded(), layout(&c));
        let items = plan(&m, &l.load(), &l, &c.settings.get(), true, &|_| None);
        assert_eq!(
            items.iter().find(|i| i.id == LLAMA).unwrap().state,
            "current"
        );
        reconcile(&c);
        assert!(
            dir.join("llama-server.exe").is_file(),
            "nothing is moved or cleaned away"
        );
        assert!(
            !old.join("refinement-runtime").exists(),
            "no new folder for what is already there"
        );
        // A new download goes to the per-kind folder, also in the default folder.
        assert_eq!(
            l.version_dir("whisper-vulkan", "1.9.5"),
            old.join("speech-engine")
                .join("whisper-vulkan")
                .join("1.9.5")
        );
    }

    /// The probe table: one row per needed component, `found` / `installed` / `kept` / `download`, with the exact
    /// place, and whether a subfolder is created.
    #[test]
    fn probe_rows_say_where_each_component_is_or_goes() {
        let d = fetch::tests::tmp("rows");
        let mine = d.join("mine");
        let m = Manifest {
            schema: 1,
            components: ["a", "b", "c", "d"]
                .map(|n| model_component(&format!("whisper-model-{n}"), n.as_bytes()))
                .to_vec(),
        };
        let (cur, s) = (Layout::new(&d), Settings::default());
        let at = cur.at(&mine);
        let ours = |l: &Layout, id: &str| {
            let dir = l.version_dir(id, "1");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(".tfl-tested"), b"ok").unwrap();
            dir
        };
        let active = |st: &mut State, id: &str| {
            st.active.insert(
                id.into(),
                install::Active {
                    version: "1".into(),
                },
            );
        };
        let mut st = State::default();
        let b = ours(&cur, "whisper-model-b");
        active(&mut st, "whisper-model-b");
        let hit = [("whisper-model-a".to_string(), mine.join("x.bin"))];
        let got = rows(&m, &st, &cur, &at, &s, &hit);
        let col = |k: &str| got.iter().map(|x| x[k].clone()).collect::<Vec<_>>();
        assert_eq!(col("state"), ["found", "kept", "download", "download"]);
        assert_eq!(
            col("name")[0],
            "whisper-model-a 1",
            "no choice: title and version"
        );
        assert_eq!(got[0]["path"], mine.join("x.bin").display().to_string());
        assert_eq!(got[1]["path"], b.join("model.bin").display().to_string());
        let target = at.version_dir("whisper-model-c", "1");
        assert_eq!(got[2]["path"], target.display().to_string());
        assert_eq!(
            (got[2]["new"].as_bool(), got[2]["size"].as_u64()),
            (Some(true), Some(1))
        );
        // The kind folder exists already: no new subfolder.
        std::fs::create_dir_all(mine.join("speech-models")).unwrap();
        assert_eq!(rows(&m, &st, &cur, &at, &s, &hit)[2]["new"], false);
        // Installed inside the folder that is looked at (the folder in use is that one).
        let mut st = State::default();
        let inside = ours(&at, "whisper-model-d");
        active(&mut st, "whisper-model-d");
        let got = rows(&m, &st, &at, &at, &s, &[]);
        assert_eq!(got[3]["state"], "installed");
        assert_eq!(
            got[3]["path"],
            inside.join("model.bin").display().to_string()
        );
    }

    /// "Copy into this folder": copied into the layout of the new folder, checked, switched to; the old folder is
    /// not touched. A source that does not match the manifest is not copied.
    #[test]
    fn copy_into_the_folder_checks_and_leaves_the_old_files() {
        let d = fetch::tests::tmp("copy");
        let (old, new) = (d.join("old"), d.join("new"));
        let good = user_model(&old, "g.bin", b"model G");
        let bad = user_model(&old, "x.bin", b"broken");
        let m = Manifest {
            schema: 1,
            components: vec![
                model_component("whisper-model-g", b"model G"),
                model_component("whisper-model-x", b"model X"),
            ],
        };
        let c = ctx(&d.join("data"));
        let to = json!({ "models_dir": new.display().to_string() });
        c.settings.edit_module(NAME, |_| Ok(((), to))).unwrap();
        let l = layout(&c);
        let mut st = State::default();
        for (id, p) in [("whisper-model-g", &good), ("whisper-model-x", &bad)] {
            st.active.insert(
                id.into(),
                install::Active {
                    version: "1".into(),
                },
            );
            st.found.insert(id.into(), p.display().to_string());
        }
        l.save(&st).unwrap();
        copy_in(&c, &m, &l);
        let st = l.load();
        let copy = l.version_dir("whisper-model-g", "1");
        assert_eq!(std::fs::read(copy.join("model.bin")).unwrap(), b"model G");
        assert!(!st.found.contains_key("whisper-model-g"));
        assert_eq!(
            l.active_dir(&st, "whisper-model-g"),
            Some(copy),
            "switched to the copy"
        );
        assert!(good.is_file() && bad.is_file(), "the old files stay");
        assert_eq!(
            st.found["whisper-model-x"],
            bad.display().to_string(),
            "still used where it is"
        );
        assert!(!l.id_dir("whisper-model-x").join("1.staging").exists());
        assert!(!l.version_dir("whisper-model-x", "1").exists());
        *rt().live.locked() = Live::default(); // the runtime is shared by all tests
    }

    /// The folder of the user: found by size and sha256 whatever the file is called, used in place, nothing written
    /// into it; what is installed elsewhere stays in use there; the default folder comes back.
    #[test]
    fn a_folder_of_the_user_is_probed_and_used_in_place() {
        let d = fetch::tests::tmp("folder");
        let mine = d.join("AIModels");
        let file = user_model(&mine, r"sub\big-one.bin", b"speech model");
        let (a, b) = (
            model_component("whisper-model-a", b"speech model"),
            model_component("whisper-model-b", b"other model"),
        );
        let m = Manifest {
            schema: 1,
            components: vec![a, b],
        };
        let data = d.join("data");
        let c = ctx(&data);
        let (l0, mut st) = (layout(&c), State::default());
        // One component of ours exists already, in the default folder.
        let ours = l0.version_dir("whisper-model-b", "1");
        std::fs::create_dir_all(&ours).unwrap();
        std::fs::write(ours.join(".tfl-tested"), b"ok").unwrap();
        std::fs::write(ours.join("model.bin"), b"other model").unwrap();
        st.active.insert(
            "whisper-model-b".into(),
            install::Active {
                version: "1".into(),
            },
        );
        l0.save(&st).unwrap();

        folder(&c, &m, &mine, true);
        let (l, st) = (layout(&c), layout(&c).load());
        assert_eq!(l.root, mine);
        assert_eq!(st.found["whisper-model-a"], file.display().to_string());
        assert_eq!(l.active_dir(&st, "whisper-model-a"), Some(file.clone()));
        // What is installed in the folder used until now stays in use there: not dropped, not downloaded again.
        let kept = ours.join("model.bin");
        assert!(st.active.contains_key("whisper-model-b"));
        assert_eq!(st.found["whisper-model-b"], kept.display().to_string());
        assert_eq!(l.active_dir(&st, "whisper-model-b"), Some(kept.clone()));
        assert!(ours.join(".tfl-tested").is_file(), "and its files stay");
        let comps: Vec<&Component> = m.components.iter().collect();
        assert_eq!(
            install::provided(&comps[..1], &st, &l, "modules.test.model_path"),
            Some(file.clone())
        );
        let probe = rt().probe.locked().clone().unwrap();
        let states: Vec<_> = probe["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["state"].as_str().unwrap())
            .collect();
        assert_eq!(states, ["found", "kept"], "nothing to download");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"speech model",
            "nothing was written into the folder"
        );
        assert_eq!(
            std::fs::read_dir(&mine).unwrap().count(),
            1,
            "nor next to it"
        );
        // Back to the default folder: the setting goes, the file of the user stays.
        folder(&c, &m, Path::new(""), true);
        assert_eq!(install::models_dir(&c.settings.get()), None);
        let found = layout(&c).load().found;
        assert!(
            found.keys().eq(["whisper-model-a"]) && file.is_file(),
            "A is kept where it is; B is ours again, no longer found"
        );
        // The app's own data folder is no models folder: removing the data would delete it.
        folder(&c, &m, &data.join("sub"), true);
        assert!(rt()
            .live
            .locked()
            .error
            .as_ref()
            .is_some_and(|e| e.contains("outside")));
        *rt().live.locked() = Live::default(); // the runtime is shared by all tests
    }

    /// A permanent "not there" tells where to get the file by hand; a transient failure keeps its own words.
    #[test]
    fn download_failures_are_typed() {
        let c = manifest::tests::component("speech", "1", "https://x/e.zip", 1, "00");
        let l = Layout::new(&fetch::tests::tmp("typed"));
        let perm = "\u{1}unavailable:https://x/e.zip";
        assert_eq!(fetch::unavailable(perm), Some("https://x/e.zip"));
        let said = failure(&c, &l, perm);
        assert!(said.contains("not available for download") && said.contains("https://x/e.zip"));
        assert!(
            said.contains("unzip it into") && said.contains("Choose folder"),
            "{said}"
        );
        let later = "The server refused the download (HTTP 503). Try again later.";
        assert_eq!(fetch::unavailable(later), None);
        assert_eq!(failure(&c, &l, later), format!("speech: {later}"));
    }

    /// The engine that ships with the app counts as installed only when it is the manifest's build, file by file;
    /// anything else is downloaded like a missing engine. A file that goes later shows at once.
    #[test]
    fn the_shipped_engine_counts_only_when_it_is_the_manifest_build() {
        let d = fetch::tests::tmp("bundled");
        let mut c = manifest::tests::component(
            "whisper-x",
            "1",
            "https://x/p.zip",
            1,
            &fetch::tests::sha(b"zip"),
        );
        let part = |n: &str, b: &[u8]| manifest::Content {
            name: n.into(),
            size: b.len() as u64,
            sha256: fetch::tests::sha(b),
        };
        c.contents = vec![part("a.dll", b"AAA"), part("b.exe", b"BBBB")];
        let put = |dir: &str, a: &[u8], b: &[u8]| {
            let p = d.join(dir);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("a.dll"), a).unwrap();
            std::fs::write(p.join("b.exe"), b).unwrap();
            p
        };
        let (ok, same_size, short) = (
            put("ok", b"AAA", b"BBBB"),
            put("x", b"AAX", b"BBBB"),
            put("s", b"AAA", b"BB"),
        );
        assert!(bundled_matches(&c, &ok));
        assert!(!bundled_matches(&c, &same_size), "the checksum decides");
        assert!(!bundled_matches(&c, &short));
        assert!(!bundled_matches(&c, &d.join("nothing")));
        std::fs::remove_file(ok.join("b.exe")).unwrap();
        assert!(
            !bundled_matches(&c, &ok),
            "a file removed after the first look"
        );
    }

    /// `--setup` leaves a model selected: the one found in the folder serves the setting when the default is not
    /// there; a pick that is served stays.
    #[test]
    fn a_model_found_in_the_folder_is_selected_when_the_default_is_not_there() {
        let d = fetch::tests::tmp("folder-pick");
        let mine = d.join("models");
        user_model(&mine, "small.bin", b"small model");
        let comp = |id: &str, body: &[u8]| {
            let mut c = model_component(id, body);
            c.choice = Some(manifest::Choice {
                name: id.into(),
                note: None,
            });
            c
        };
        let m = Manifest {
            schema: 1,
            components: vec![
                comp("whisper-model-a", b"big model"),
                comp("whisper-model-b", b"small model"),
            ],
        };
        let c = ctx(&d.join("data"));
        folder(&c, &m, &mine, true);
        let (l, key) = (layout(&c), "modules.test.model_path");
        let st = l.load();
        assert_eq!(
            st.chosen.get(key).map(String::as_str),
            Some("whisper-model-b")
        );
        let comps: Vec<&Component> = m.components.iter().filter(|c| chosen(&m, &st, c)).collect();
        assert_eq!(
            install::provided(&comps, &st, &l, key),
            Some(mine.join("small.bin"))
        );
        // The default turns up later: the model in use stays in use.
        user_model(&mine, "big.bin", b"big model");
        folder(&c, &m, &mine, true);
        assert_eq!(
            l.load().chosen.get(key).map(String::as_str),
            Some("whisper-model-b")
        );
        *rt().live.locked() = Live::default(); // the runtime is shared by all tests
    }

    /// "Check and repair": a damaged component is forgotten and fetched again; a file of the user's is never deleted.
    #[test]
    fn repair_forgets_what_fails_and_keeps_the_users_files() {
        let d = fetch::tests::tmp("repair");
        let mine = d.join("mine");
        let kept = user_model(&mine, "b.bin", b"model B but damaged");
        let m = Manifest {
            schema: 1,
            components: vec![
                model_component("whisper-model-a", b"model A"),
                model_component("whisper-model-b", b"model B"),
                model_component("whisper-model-c", b"model C"),
            ],
        };
        let (c, l) = (ctx(&d), Layout::new(&d));
        let mut st = State::default();
        for (id, body) in [
            ("whisper-model-a", &b"model A broken"[..]),
            ("whisper-model-c", b"model C"),
        ] {
            let dir = l.version_dir(id, "1");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(".tfl-tested"), b"ok").unwrap();
            std::fs::write(dir.join("model.bin"), body).unwrap();
            st.active.insert(
                id.into(),
                install::Active {
                    version: "1".into(),
                },
            );
        }
        st.active.insert(
            "whisper-model-b".into(),
            install::Active {
                version: "1".into(),
            },
        );
        st.found
            .insert("whisper-model-b".into(), kept.display().to_string());
        l.save(&st).unwrap();
        let fixed = repair(&c, &m, &l).unwrap();
        assert_eq!(fixed, ["whisper-model-a", "whisper-model-b"]);
        let st = l.load();
        assert_eq!(
            st.active.keys().collect::<Vec<_>>(),
            ["whisper-model-c"],
            "A and B are due again, C is fine"
        );
        assert!(
            !l.version_dir("whisper-model-a", "1").exists(),
            "our folder of A is gone"
        );
        assert!(kept.is_file(), "the file of the user stays");
        let items = plan(&m, &st, &l, &c.settings.get(), true, &|_| None);
        assert_eq!(
            to_install(&items, Take::Setup, true),
            ["whisper-model-a", "whisper-model-b"]
        );
    }

    /// A module component (refinement) activates as soon as no dictation runs, also while the speech engine
    /// runs (the Idle event after a take never stops it); engine and speech components keep waiting for it.
    #[test]
    fn module_components_do_not_wait_for_the_engine() {
        // (busy, engine idle?, interactive, touches engine) -> wait / go / stop the engine first
        assert_eq!(swap_rule(true, None, true, false), None, "dictation runs");
        assert_eq!(swap_rule(true, Some(true), true, true), None);
        assert_eq!(
            swap_rule(false, Some(false), false, false),
            Some(false),
            "module, engine busy"
        );
        assert_eq!(
            swap_rule(false, Some(true), false, false),
            Some(false),
            "module, engine untouched"
        );
        assert_eq!(
            swap_rule(false, None, false, true),
            Some(false),
            "no engine running"
        );
        assert_eq!(
            swap_rule(false, Some(true), false, true),
            None,
            "engine runs, not asked"
        );
        assert_eq!(
            swap_rule(false, Some(false), true, true),
            None,
            "engine takes a request"
        );
        assert_eq!(
            swap_rule(false, Some(true), true, true),
            Some(true),
            "asked: stop the idle engine"
        );
    }

    #[test]
    fn progress_lines_for_the_installer() {
        let mut l = Live::start("downloading", "Speech model".into());
        (l.done, l.total) = (341, 1000);
        assert_eq!(progress_line(&l), "Speech model 30 %");
        l.phase = "testing";
        assert_eq!(progress_line(&l), "Testing Speech model");
        l = Live::start("idle", String::new());
        l.note = Some("Found 2 existing file(s).".into());
        assert_eq!(progress_line(&l), "Found 2 existing file(s).");
    }

    /// The app's own update is looked up only after a click: not at the start, not by the daily check, not by
    /// an event, and `status` only reads. The online part has one call site, inside the `CheckNow` branch.
    #[test]
    fn the_app_update_waits_for_the_click() {
        use std::sync::atomic::Ordering::Relaxed;
        let d = fetch::tests::tmp("appclick");
        let c = ctx(&d);
        let before = selfupdate::tests::LOOKS.load(Relaxed);
        Updater.init(&c).unwrap();
        Updater.on_event(&c, &Event::Engine { running: false });
        run(&c, Job::Check);
        run(&c, Job::Activate);
        Updater.command(&c, "status", Value::Null).unwrap();
        assert_eq!(selfupdate::tests::LOOKS.load(Relaxed), before);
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
        let none = selfupdate::verdict(Err(
            "Could not fetch a valid release JSON from the remote".into()
        ));
        assert_eq!(
            (none.state, none.text.as_str()),
            ("unknown", "No app release published yet")
        );
    }

    static ENV: Mutex<()> = Mutex::new(());

    /// `--setup --dir` over an existing settings.json: the vocabulary and every other value stay, only
    /// `modules.updater.models_dir` is set. With the app running (it holds `app.lock`) the file is not touched at all.
    #[test]
    fn setup_writes_only_the_models_folder_and_never_under_a_running_app() {
        let d = fetch::tests::tmp("setup-in");
        let file = d.join("settings.json");
        let before = r#"{
  "hotkey_ptt": "Ctrl+Alt+X",
  "language": "de",
  "modules": {
    "vocab": { "enabled": true, "terms": ["Tauri", "Whisper"] },
    "from_the_future": { "x": 1 }
  }
}"#;
        std::fs::write(&file, before).unwrap();
        let mine = fetch::tests::tmp("setup-mine"); // outside the data folder
        let m = Manifest {
            schema: 1,
            components: vec![model_component("whisper-model-a", b"model A")],
        };
        let c = setup_in(&d, |c| folder(c, &m, &mine, true)).expect("no app runs");
        *rt().live.locked() = Live::default(); // the runtime is shared by all tests
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let old: Value = serde_json::from_str(before).unwrap();
        assert_eq!(
            after["modules"]["updater"]["models_dir"],
            json!(mine.display().to_string())
        );
        assert_eq!(
            after["modules"]["vocab"], old["modules"]["vocab"],
            "vocabulary unchanged"
        );
        assert_eq!(
            after["modules"]["from_the_future"],
            old["modules"]["from_the_future"]
        );
        assert_eq!(
            (&after["hotkey_ptt"], &after["language"]),
            (&old["hotkey_ptt"], &old["language"])
        );
        assert_eq!(
            after["modules"].as_object().unwrap().len(),
            3,
            "no defaults were added"
        );
        assert_eq!(install::models_dir(&c.settings.get()), Some(mine.clone()));

        // The app runs: nothing is written, the jobs do not even start.
        let held = std::fs::read(&file).unwrap();
        assert!(crate::core::guard::hold(&d));
        let mut ran = false;
        assert!(setup_in(&d, |_| ran = true).is_none() && !ran);
        assert_eq!(
            std::fs::read(&file).unwrap(),
            held,
            "settings.json unchanged while the app runs"
        );

        // No settings.json at all (a fresh install): the file is created holding only the folder.
        let fresh = fetch::tests::tmp("setup-fresh");
        setup_in(&fresh, |c| folder(c, &m, &mine, true)).expect("no app runs");
        *rt().live.locked() = Live::default();
        let made: Value =
            serde_json::from_str(&std::fs::read_to_string(fresh.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            made,
            json!({ "modules": { "updater": { "models_dir": mine.display().to_string() } } })
        );
    }

    #[test]
    fn a_big_download_checks_the_room_and_a_failed_check_never_blocks() {
        let dir = Path::new(r"C:\Users\x\models");
        let (two_gb, half_gb) = (2_000_000_000, 500_000_000);
        let e = space_short(two_gb, Some(half_gb), dir).unwrap();
        assert_eq!(
            e,
            "Needs about 2.0 GB, 0.5 GB free on C:. Choose another folder under Storage."
        );
        assert_eq!(
            space_short(two_gb, Some(two_gb), dir),
            None,
            "exactly enough"
        );
        assert_eq!(space_short(two_gb, Some(2 * two_gb), dir), None);
        assert_eq!(
            space_short(two_gb, None, dir),
            None,
            "the check itself failed"
        );
        assert_eq!(
            space_short(LARGE, Some(0), dir),
            None,
            "not over 200 MB: no check"
        );
    }

    #[test]
    fn the_free_space_of_a_folder_that_does_not_exist_yet_is_its_drive() {
        let there = std::env::temp_dir();
        let free = crate::core::platform::free_space(&there.join("tfl-not-yet").join("a"));
        assert!(free.is_some_and(|f| f > 0), "{free:?}");
    }
}
