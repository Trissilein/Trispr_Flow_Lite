//! Optional features. Each module is a Cargo feature AND has a run-time
//! `modules.<name>.enabled` setting. Core talks to modules only through
//! events, `TextStages` and `module_call`; it never names one.
//!
//! Add a module: create `modules/<name>/mod.rs`, add the feature in
//! Cargo.toml and one `#[cfg]` line in `all()`. Remove: the reverse.

#[cfg(feature = "overlay")]
pub mod overlay;
#[cfg(feature = "refinement")]
pub mod refinement;

use crate::core::events::{Event, EventBus};
use crate::core::pipeline::TextStages;
use crate::core::settings::SettingsStore;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// What a module may use. `app` is `None` in the headless self-test.
#[derive(Clone)]
#[allow(dead_code)] // `app` and `data_dir` are for modules from wave 2 on
pub struct ModuleContext {
    pub app: Option<tauri::AppHandle>,
    pub settings: Arc<SettingsStore>,
    pub bus: Arc<EventBus>,
    pub data_dir: PathBuf,
}

pub trait Module: Send + Sync {
    /// Stable name: Cargo feature, settings key, frontend folder.
    fn name(&self) -> &'static str;
    fn default_enabled(&self) -> bool;
    /// Called when the module becomes enabled (start, or switched on).
    fn init(&self, _ctx: &ModuleContext) -> Result<(), String> {
        Ok(())
    }
    /// Every event while enabled. Must return quickly; spawn for slow work.
    fn on_event(&self, _ctx: &ModuleContext, _event: &Event) {}
    /// `Some(deadline)` makes this module a text stage (pipeline state Refining).
    fn text_stage(&self) -> Option<Duration> {
        None
    }
    /// Transform the cleaned text. Errors and missed deadlines keep the input.
    fn transform_text(&self, _ctx: &ModuleContext, text: &str) -> Result<String, String> {
        Ok(text.to_string())
    }
    /// Frontend entry point: `invoke("module_call", {module, method, args})`.
    fn command(&self, _ctx: &ModuleContext, method: &str, _args: Value) -> Result<Value, String> {
        Err(format!("{}: unknown method '{method}'", self.name()))
    }
    /// Called when switched off or at app exit. Free windows, children, VRAM.
    fn shutdown(&self, _ctx: &ModuleContext) {}
}

/// Every module compiled into this build. The one place modules are listed.
#[allow(unused_mut, clippy::vec_init_then_push)]
pub fn all() -> Vec<Arc<dyn Module>> {
    let mut v: Vec<Arc<dyn Module>> = Vec::new();
    #[cfg(feature = "overlay")]
    v.push(Arc::new(overlay::Overlay));
    #[cfg(feature = "refinement")]
    v.push(Arc::new(refinement::Refinement));
    v
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ModuleInfo {
    pub name: &'static str,
    pub enabled: bool,
}

pub struct Registry {
    modules: Vec<Arc<dyn Module>>,
    active: Mutex<HashSet<&'static str>>,
    ctx: OnceLock<ModuleContext>,
}

impl Registry {
    pub fn new(modules: Vec<Arc<dyn Module>>) -> Arc<Self> {
        Arc::new(Self {
            modules,
            active: Mutex::new(HashSet::new()),
            ctx: OnceLock::new(),
        })
    }

    /// Store the context, add missing `enabled` settings, start enabled modules,
    /// and forward bus events to them.
    pub fn start(self: &Arc<Self>, ctx: ModuleContext) {
        for m in &self.modules {
            ctx.settings.ensure_module(m.name(), m.default_enabled());
        }
        let _ = ctx.settings.save();
        let bus = ctx.bus.clone();
        let _ = self.ctx.set(ctx);
        let me = self.clone();
        bus.subscribe(move |e| me.dispatch(e));
        self.sync();
    }

    fn active(&self) -> std::sync::MutexGuard<'_, HashSet<&'static str>> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_active(&self, name: &str) -> bool {
        self.active().contains(name)
    }

    /// Bring modules in line with their `enabled` settings.
    pub fn sync(&self) {
        let Some(ctx) = self.ctx.get() else { return };
        let settings = ctx.settings.get();
        for m in &self.modules {
            let want = settings.module_enabled(m.name(), m.default_enabled());
            let have = self.is_active(m.name());
            if want && !have {
                match m.init(ctx) {
                    Ok(()) => {
                        self.active().insert(m.name());
                        log::info!("module {}: on", m.name());
                    }
                    Err(e) => ctx.bus.publish(Event::Error {
                        stage: m.name().into(),
                        message: e,
                    }),
                }
            } else if !want && have {
                self.active().remove(m.name());
                m.shutdown(ctx);
                log::info!("module {}: off", m.name());
            }
        }
    }

    fn dispatch(&self, event: &Event) {
        let Some(ctx) = self.ctx.get() else { return };
        for m in &self.modules {
            if self.is_active(m.name()) {
                m.on_event(ctx, event);
            }
        }
    }

    pub fn infos(&self) -> Vec<ModuleInfo> {
        self.modules
            .iter()
            .map(|m| ModuleInfo {
                name: m.name(),
                enabled: self.is_active(m.name()),
            })
            .collect()
    }

    pub fn command(&self, module: &str, method: &str, args: Value) -> Result<Value, String> {
        let ctx = self.ctx.get().ok_or("modules not started")?;
        let m = self
            .modules
            .iter()
            .find(|m| m.name() == module)
            .ok_or_else(|| format!("module '{module}' is not in this build"))?;
        if !self.is_active(module) {
            return Err(format!("module '{module}' is switched off"));
        }
        m.command(ctx, method, args)
    }

    pub fn shutdown_all(&self) {
        let Some(ctx) = self.ctx.get() else { return };
        for m in &self.modules {
            if self.active().remove(m.name()) {
                m.shutdown(ctx);
            }
        }
    }
}

impl TextStages for Registry {
    fn has_stage(&self) -> bool {
        self.modules
            .iter()
            .any(|m| m.text_stage().is_some() && self.is_active(m.name()))
    }

    fn run(&self, text: &str) -> String {
        let Some(ctx) = self.ctx.get() else {
            return text.to_string();
        };
        let mut current = text.to_string();
        for m in &self.modules {
            let Some(deadline) = m.text_stage() else {
                continue;
            };
            if !self.is_active(m.name()) {
                continue;
            }
            let (tx, rx) = channel();
            let (m2, ctx2, input) = (m.clone(), ctx.clone(), current.clone());
            std::thread::spawn(move || {
                let _ = tx.send(m2.transform_text(&ctx2, &input));
            });
            match rx.recv_timeout(deadline) {
                Ok(Ok(out)) if !out.trim().is_empty() => current = out,
                Ok(Ok(_)) => log::warn!("module {}: empty result, keeping text", m.name()),
                Ok(Err(e)) => log::warn!("module {}: {e}, keeping text", m.name()),
                Err(_) => log::warn!(
                    "module {}: missed its {} ms deadline, keeping text",
                    m.name(),
                    deadline.as_millis()
                ),
            }
        }
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::Settings;
    use serde_json::json;

    struct Upper(Duration, u64);
    impl Module for Upper {
        fn name(&self) -> &'static str {
            "upper"
        }
        fn default_enabled(&self) -> bool {
            false
        }
        fn text_stage(&self) -> Option<Duration> {
            Some(self.0)
        }
        fn transform_text(&self, _: &ModuleContext, t: &str) -> Result<String, String> {
            std::thread::sleep(Duration::from_millis(self.1));
            Ok(t.to_uppercase())
        }
    }

    fn registry(m: Upper) -> (Arc<Registry>, Arc<SettingsStore>) {
        let settings = Arc::new(SettingsStore::in_memory(Settings::default()));
        let r = Registry::new(vec![Arc::new(m)]);
        r.start(ModuleContext {
            app: None,
            settings: settings.clone(),
            bus: Arc::new(EventBus::default()),
            data_dir: std::env::temp_dir(),
        });
        (r, settings)
    }

    fn enable(r: &Registry, s: &SettingsStore, on: bool) {
        s.update(&json!({"modules": {"upper": {"enabled": on}}}), |_| Ok(()))
            .unwrap();
        r.sync();
    }

    #[test]
    fn default_off_then_switched_on_and_off() {
        let (r, s) = registry(Upper(Duration::from_secs(1), 0));
        assert!(!r.has_stage());
        assert_eq!(r.run("abc"), "abc");
        enable(&r, &s, true);
        assert!(r.has_stage());
        assert_eq!(r.run("abc"), "ABC");
        assert_eq!(
            r.infos(),
            vec![ModuleInfo {
                name: "upper",
                enabled: true
            }]
        );
        enable(&r, &s, false);
        assert!(!r.has_stage());
        assert!(r.command("upper", "x", Value::Null).is_err());
    }

    #[test]
    fn missed_deadline_keeps_text() {
        let (r, s) = registry(Upper(Duration::from_millis(20), 300));
        enable(&r, &s, true);
        assert_eq!(r.run("abc"), "abc");
    }

    #[test]
    fn unknown_module_command() {
        let (r, _) = registry(Upper(Duration::from_secs(1), 0));
        assert!(r
            .command("nope", "x", Value::Null)
            .unwrap_err()
            .contains("not in this build"));
    }

    #[test]
    fn compiled_modules_have_unique_names() {
        let names: Vec<_> = all().iter().map(|m| m.name()).collect();
        let set: HashSet<_> = names.iter().collect();
        assert_eq!(names.len(), set.len());
        #[cfg(feature = "overlay")]
        assert!(names.contains(&"overlay"));
        #[cfg(not(feature = "refinement"))]
        assert!(!names.contains(&"refinement"));
    }
}
