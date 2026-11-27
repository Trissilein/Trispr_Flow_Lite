//! Finding what the user already has. A folder is searched (a few levels deep, local drives only, never a network
//! path) for the files of the manifest's components: first by size, and only a file of the right size is read to check
//! its sha256. A match is used in place, nothing is copied or downloaded. A pack (engine, runtime) matches when one
//! folder holds every file of its `contents` under the manifest's names.

use super::{fetch, install, manifest::Component};
use crate::core::{paths, platform};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// Folder levels below the chosen one that are searched.
const DEPTH: usize = 4;
/// Files looked at at most: a whole drive chosen by mistake ends here.
const MAX_FILES: usize = 100_000;

/// A folder on this PC, never a network path or drive.
pub fn check_local(dir: &Path) -> Result<(), String> {
    if paths::is_network(&dir.to_string_lossy()) || platform::remote_drive(dir) {
        return Err(paths::NETWORK_REFUSED.into());
    }
    Ok(())
}

/// A folder this app may read: it is on this PC and exists.
pub fn check_dir(dir: &Path) -> Result<(), String> {
    check_local(dir)?;
    if !dir.is_absolute() || !dir.is_dir() {
        return Err("This folder does not exist.".into());
    }
    Ok(())
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<(PathBuf, u64)>, until: Option<Instant>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (p, Ok(t)) = (e.path(), e.file_type()) else {
            continue;
        };
        if out.len() >= MAX_FILES || until.is_some_and(|u| Instant::now() >= u) {
            return;
        }
        if t.is_dir() && !t.is_symlink() && depth < DEPTH {
            walk(&p, depth + 1, out, until);
        } else if !t.is_dir() && p.extension().is_none_or(|x| x != "part") {
            // A link to a file counts with the size of the file.
            if let Ok(m) = std::fs::metadata(&p) {
                out.push((p, m.len()));
            }
        }
    }
}

/// The file (a model) or folder (a pack) in `files` that is `c`, if any.
fn find_one(
    c: &Component,
    files: &[(PathBuf, u64)],
    cancel: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    if let Some(first) = c.contents.first() {
        let named = |p: &Path| p.file_name().is_some_and(|n| n == first.name.as_str());
        for dir in files
            .iter()
            .filter(|(p, n)| *n == first.size && named(p))
            .filter_map(|(p, _)| p.parent())
        {
            if install::verify(c, dir, cancel, false).is_ok() {
                return Ok(Some(dir.to_path_buf()));
            }
        }
        return Ok(None);
    }
    let f = &c.files[0];
    for (p, _) in files.iter().filter(|(_, n)| *n == f.size) {
        if fetch::sha256_file(p, cancel)? == f.sha256 {
            return Ok(Some(p.clone()));
        }
    }
    Ok(None)
}

/// Every component with a match in `dir`, as (id, path). `on` hears the component being looked at.
pub fn find(
    components: &[Component],
    dir: &Path,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(&str),
) -> Result<Vec<(String, PathBuf)>, String> {
    check_dir(dir)?;
    let mut files = Vec::new();
    walk(dir, 0, &mut files, None);
    log::info!(
        "updater: looked at {} files in {}",
        files.len(),
        dir.display()
    );
    let mut out = Vec::new();
    for c in components {
        on(&c.title);
        if let Some(p) = find_one(c, &files, cancel)? {
            log::info!(
                "updater: {}: found existing {} (size and sha256 match)",
                c.id,
                p.display()
            );
            out.push((c.id.clone(), p));
        }
    }
    Ok(out)
}

/// A Whisper model the installer found: the folder that holds it and the manifest's name for it.
#[derive(Debug, PartialEq)]
pub struct Found {
    pub dir: PathBuf,
    pub model: String,
}

/// Folders where Whisper models are likely kept, existing ones only (no disk scan): this app's default, the old
/// Trispr Flow's, `AIModels` and `models` on each drive, in the profile, and `GIT\*\models` one level deep.
pub fn places(local: &Path, user: &Path, drives: &[PathBuf]) -> Vec<PathBuf> {
    let mut v = vec![
        local.join("TrisprFlowLite").join("components"),
        local.join("Trispr Flow").join("models"),
    ];
    for d in drives {
        v.extend([d.join("AIModels"), d.join("models")]);
    }
    v.extend([user.join("models"), user.join(".cache").join("whisper")]);
    for d in drives {
        for e in std::fs::read_dir(d.join("GIT"))
            .into_iter()
            .flatten()
            .flatten()
        {
            v.extend([
                e.path().join("models"),
                e.path().join("whisper.cpp").join("models"),
            ]);
        }
    }
    v.retain(|p| p.is_dir());
    v
}

/// The best folder among `places`: the one holding the first of `models` (the manifest's default), else the first
/// folder holding any of them. Size first, then sha256; stops at `until` or when `cancel` is set (a hash in progress).
pub fn find_models(
    models: &[Component],
    places: &[PathBuf],
    until: Instant,
    cancel: &AtomicBool,
) -> Option<Found> {
    let mut best: Option<(usize, PathBuf)> = None;
    'places: for place in places.iter().filter(|p| check_dir(p).is_ok()) {
        let mut files = Vec::new();
        walk(place, 0, &mut files, Some(until));
        for (i, c) in models.iter().enumerate() {
            if best.as_ref().is_some_and(|b| b.0 <= i) {
                break;
            }
            match find_one(c, &files, cancel) {
                Ok(Some(p)) => best = Some((i, p.parent().unwrap_or(place).to_path_buf())),
                Ok(None) => {}
                Err(_) => break 'places,
            }
        }
        if best.as_ref().is_some_and(|b| b.0 == 0) || Instant::now() >= until {
            break;
        }
    }
    best.map(|(i, dir)| Found {
        dir,
        model: models[i]
            .choice
            .as_ref()
            .map_or(models[i].title.clone(), |c| c.name.clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::updater::fetch::tests::{sha, tmp};
    use crate::modules::updater::manifest::tests::component;

    #[test]
    fn matches_by_size_then_sha_whatever_the_name() {
        let d = tmp("probe");
        let sub = d.join("a").join("b");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("my-model.bin"), b"0123456789").unwrap();
        std::fs::write(d.join("same-size.bin"), b"abcdefghij").unwrap();
        std::fs::write(d.join("other.bin"), b"short").unwrap();
        let mut c = component("m", "1", "https://x/m.bin", 10, &sha(b"0123456789"));
        c.files[0].name = Some("ggml-m.bin".into());
        let none = AtomicBool::new(false);
        let got = find(&[c.clone()], &d, &none, &mut |_| {}).unwrap();
        assert_eq!(got, vec![("m".to_string(), sub.join("my-model.bin"))]);
        // The wrong content of the right size is no match.
        c.files[0].sha256 = sha(b"nothing");
        assert!(find(&[c], &d, &none, &mut |_| {}).unwrap().is_empty());
    }

    #[test]
    fn a_pack_needs_every_file_in_one_folder() {
        let d = tmp("probe-pack");
        let (ok, half) = (d.join("ok"), d.join("half"));
        for p in [&ok, &half] {
            std::fs::create_dir_all(p).unwrap();
            std::fs::write(p.join("a.dll"), b"AAA").unwrap();
        }
        std::fs::write(ok.join("b.exe"), b"BBBB").unwrap();
        let mut c = component("whisper-x", "1", "https://x/p.zip", 1, &sha(b"zip"));
        let x = |n: &str, b: &[u8]| crate::modules::updater::manifest::Content {
            name: n.into(),
            size: b.len() as u64,
            sha256: sha(b),
        };
        c.contents = vec![x("a.dll", b"AAA"), x("b.exe", b"BBBB")];
        let got = find(&[c], &d, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(got, vec![("whisper-x".to_string(), ok)]);
    }

    #[test]
    fn places_are_the_likely_folders_that_exist() {
        let d = tmp("places");
        let (local, user, drive) = (d.join("local"), d.join("user"), d.join("D"));
        for p in [
            local.join("Trispr Flow").join("models"),
            drive.join("AIModels"),
            drive.join("GIT").join("a").join("models"),
            drive
                .join("GIT")
                .join("b")
                .join("whisper.cpp")
                .join("models"),
            drive.join("GIT").join("c"),
            user.join(".cache").join("whisper"),
        ] {
            std::fs::create_dir_all(p).unwrap();
        }
        let got = places(&local, &user, std::slice::from_ref(&drive));
        let want = [
            local.join("Trispr Flow").join("models"),
            drive.join("AIModels"),
            user.join(".cache").join("whisper"),
            drive.join("GIT").join("a").join("models"),
            drive
                .join("GIT")
                .join("b")
                .join("whisper.cpp")
                .join("models"),
        ];
        assert_eq!(got.len(), want.len());
        assert!(want.iter().all(|w| got.contains(w)));
        assert!(!got.iter().any(|p| p.ends_with("c")));
    }

    #[test]
    fn best_folder_holds_the_default_else_the_first_model() {
        let d = tmp("best");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(a.join("x")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let model = |name: &str, body: &[u8]| {
            let mut c = component(name, "1", "https://x/m.bin", body.len() as u64, &sha(body));
            c.choice = Some(crate::modules::updater::manifest::Choice {
                name: name.into(),
                note: None,
            });
            c
        };
        let models = [model("big", b"BIGBIG"), model("small", b"sm")];
        std::fs::write(a.join("x").join("any.bin"), b"sm").unwrap();
        let far = Instant::now() + std::time::Duration::from_secs(30);
        let none = AtomicBool::new(false);
        let run = |places: &[PathBuf]| find_models(&models, places, far, &none);
        // Only the small one: found, with the folder that holds the file.
        let f = run(&[a.clone(), b.clone()]).unwrap();
        assert_eq!((f.model.as_str(), f.dir), ("small", a.join("x")));
        // The default in a later place beats the small one in an earlier place.
        std::fs::write(b.join("ggml.bin"), b"BIGBIG").unwrap();
        let f = run(&[a.clone(), b.clone()]).unwrap();
        assert_eq!((f.model.as_str(), f.dir), ("big", b.clone()));
        // A file of the right size with other content, or no place: nothing.
        std::fs::write(b.join("ggml.bin"), b"XXXXXX").unwrap();
        assert!(run(&[b]).is_none());
        assert!(run(&[]).is_none());
    }

    #[test]
    fn network_paths_are_refused() {
        assert!(check_dir(Path::new(r"\\server\share")).is_err());
        assert!(check_dir(Path::new(r"\\?\C:\x")).is_err());
        assert!(check_dir(Path::new(r"Z:\nowhere")).is_err());
    }
}
