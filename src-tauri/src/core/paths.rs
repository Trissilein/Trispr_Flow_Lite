//! Paths the user sets or the app shows: checks with one English sentence
//! each (for `update_settings` and for modules through
//! `Module::check_settings`), and the lexical clean-up of `..` for display.

use crate::core::settings::Settings;
use std::path::{Component, Path, PathBuf};

/// `update_settings`: an engine folder or model file the user changed must
/// be usable; empty (null) stays allowed and means "the default". Unchanged
/// values are not checked, so a folder that went away later does not block
/// saving other settings. `Err((field, sentence))`.
pub fn check_settings(before: &Settings, after: &Settings) -> Result<(), (&'static str, String)> {
    let set = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    if set(&after.engine_dir) != set(&before.engine_dir) {
        if let Some(p) = set(&after.engine_dir) {
            check_folder(&p, Some("whisper-server.exe")).map_err(|m| ("engine_dir", m))?;
        }
    }
    if set(&after.model_path) != set(&before.model_path) {
        if let Some(p) = set(&after.model_path) {
            check_file(&p, &["bin"]).map_err(|m| ("model_path", m))?;
        }
    }
    Ok(())
}

/// What every path check says to `\\host\share`, `\\?\C:\x` and `\\.\dev`.
pub const NETWORK_REFUSED: &str =
    "Network and device paths are not allowed; use a folder on this PC.";

/// A UNC, `\\?\` or `\\.\` path (also with `/`): opening it makes Windows
/// talk to another machine with the user's credentials, or reach a device.
/// No path the user sets, the app opens or an export writes may be one.
pub fn is_network(path: &str) -> bool {
    let p = path.trim();
    p.starts_with(r"\\") || p.starts_with("//")
}

/// `a\b\..\c` -> `a\c`, `.` dropped; nothing is read from disk. Lexical on
/// purpose: `canonicalize` needs the path to exist, resolves junctions (the
/// AIHub folders are junctions) and returns the `\\?\` form, which the
/// child processes and Explorer handle badly. Forward slashes become `\`.
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                // Nothing is above the root.
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(".."),
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A folder that exists and, when `must_contain` is given, holds that file.
pub fn check_folder(path: &str, must_contain: Option<&str>) -> Result<(), String> {
    if is_network(path) {
        return Err(NETWORK_REFUSED.into());
    }
    let p = Path::new(path.trim());
    if !p.is_absolute() {
        return Err("Enter a full path, for example C:\\Tools\\engine.".into());
    }
    if !p.is_dir() {
        return Err("This folder does not exist.".into());
    }
    match must_contain {
        Some(file) if !p.join(file).is_file() => Err(format!("This folder has no {file}.")),
        _ => Ok(()),
    }
}

/// A file that exists and has one of `extensions` (lower case, without dot).
pub fn check_file(path: &str, extensions: &[&str]) -> Result<(), String> {
    if is_network(path) {
        return Err(NETWORK_REFUSED.into());
    }
    let p = Path::new(path.trim());
    if !p.is_absolute() {
        return Err("Enter a full path, for example C:\\Models\\model.bin.".into());
    }
    if p.is_dir() {
        return Err("This is a folder; choose the file.".into());
    }
    if !p.is_file() {
        return Err("This file does not exist.".into());
    }
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !extensions.is_empty() && !extensions.contains(&ext.as_str()) {
        let list: Vec<String> = extensions.iter().map(|e| format!(".{e}")).collect();
        return Err(format!("Choose a {} file.", list.join(" or ")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_engine_paths_must_exist() {
        let dir = std::env::temp_dir().join(format!("tfl-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let before = Settings::default();
        let with = |engine: Option<String>, model: Option<String>| Settings {
            engine_dir: engine,
            model_path: model,
            ..Settings::default()
        };
        let gone = Some(dir.join("gone").display().to_string());
        let (field, msg) = check_settings(&before, &with(gone.clone(), None)).unwrap_err();
        assert_eq!(
            (field, msg.as_str()),
            ("engine_dir", "This folder does not exist.")
        );
        let here = Some(dir.display().to_string());
        assert_eq!(
            check_settings(&before, &with(here.clone(), None))
                .unwrap_err()
                .1,
            "This folder has no whisper-server.exe."
        );
        let (field, _) = check_settings(&before, &with(None, gone.clone())).unwrap_err();
        assert_eq!(field, "model_path");
        // Empty means the default; an unchanged dead path does not block other changes.
        check_settings(&before, &with(Some(" ".into()), None)).unwrap();
        check_settings(&with(gone.clone(), None), &with(gone, None)).unwrap();
        std::fs::write(dir.join("whisper-server.exe"), b"").unwrap();
        std::fs::write(dir.join("m.bin"), b"").unwrap();
        check_settings(
            &before,
            &with(here, Some(dir.join("m.bin").display().to_string())),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dots_are_removed_lexically() {
        assert_eq!(
            normalize(Path::new(r"D:\GIT\x\src-tauri/../spikes/rt195\.\vulkan")),
            PathBuf::from(r"D:\GIT\x\spikes\rt195\vulkan")
        );
        assert_eq!(normalize(Path::new(r"..\a\..\b")), PathBuf::from(r"..\b"));
        assert_eq!(normalize(Path::new(r"C:\..\a")), PathBuf::from(r"C:\a"));
    }

    #[test]
    fn network_and_device_paths_are_refused() {
        for p in [
            r"\\host\share\engine",
            r"\\?\C:\Tools",
            r"\\.\PhysicalDrive0",
            "//host/share/m.bin",
            r"  \\host\share",
        ] {
            assert!(is_network(p), "{p}");
            assert_eq!(check_folder(p, None).unwrap_err(), NETWORK_REFUSED, "{p}");
            assert_eq!(check_file(p, &["bin"]).unwrap_err(), NETWORK_REFUSED, "{p}");
        }
        for p in [r"C:\Tools", r"D:\a\b.bin", "relative", ""] {
            assert!(!is_network(p), "{p}");
        }
    }

    #[test]
    fn folder_and_file_checks_say_what_is_wrong() {
        let dir = std::env::temp_dir().join(format!("tfl-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.display().to_string();
        assert_eq!(
            check_folder(&format!(r"{d}\gone"), None).unwrap_err(),
            "This folder does not exist."
        );
        assert_eq!(
            check_folder(&d, Some("whisper-server.exe")).unwrap_err(),
            "This folder has no whisper-server.exe."
        );
        std::fs::write(dir.join("whisper-server.exe"), b"").unwrap();
        check_folder(&d, Some("whisper-server.exe")).unwrap();
        assert!(check_folder("relative", None)
            .unwrap_err()
            .starts_with("Enter a full path"));

        let model = dir.join("m.bin");
        assert_eq!(
            check_file(&model.display().to_string(), &["bin"]).unwrap_err(),
            "This file does not exist."
        );
        std::fs::write(&model, b"").unwrap();
        check_file(&model.display().to_string(), &["bin"]).unwrap();
        std::fs::write(dir.join("m.txt"), b"").unwrap();
        assert_eq!(
            check_file(&dir.join("m.txt").display().to_string(), &["bin", "gguf"]).unwrap_err(),
            "Choose a .bin or .gguf file."
        );
        assert_eq!(
            check_file(&d, &["bin"]).unwrap_err(),
            "This is a folder; choose the file."
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
