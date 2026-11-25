//! "Check now" against the real upstream sources: the recent releases of whisper.cpp and llama.cpp (GitHub
//! releases API), with the Windows Vulkan zip of each (URL, size, the sha256 GitHub reports), compared with what
//! runs here. One request per source, only on the click, HTTPS only, short timeouts, a size cap, no token and
//! nothing about the user. The list stays in memory; "Install" in a version list downloads a zip named here,
//! pinned by its size and digest, and only after a click (`mod.rs`, `version_component`).

use super::fetch;
use super::manifest::{compare_versions, is_sha256};
use serde::Serialize;
use serde_json::Value;
use std::cmp::Ordering;

/// llama.cpp's 100 newest releases (one per commit, about two weeks) are about 7 MB (38 assets each); whisper.cpp's six 150 KB.
const CAP: u64 = 12 << 20;
const ENGINE: &str = "https://api.github.com/repos/ggml-org/whisper.cpp/releases?per_page=6";
const RUNTIME: &str = "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=100";

/// The Windows Vulkan x64 zip of a release, as GitHub lists it. Only with a size and a sha256 digest.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// One release: its tag, the day it was published and the Vulkan zip when it has one (whisper.cpp publishes none).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Release {
    pub tag: String,
    pub date: String,
    pub asset: Option<Asset>,
}

/// What one source says. `state`: `ok`, `newer`, `unknown` (cannot be compared), `error`; `releases` newest first as listed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Verdict {
    pub state: &'static str,
    pub text: String,
    pub releases: Vec<Release>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Upstream {
    pub at: u64,
    pub engine: Verdict,
    pub runtime: Verdict,
}

impl Upstream {
    /// The verdict of the runtime source (llama.cpp) or the engine source (whisper.cpp).
    pub fn of(&self, runtime: bool) -> &Verdict {
        if runtime {
            &self.runtime
        } else {
            &self.engine
        }
    }
}

fn windows_vulkan(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("win") && n.contains("vulkan") && n.ends_with("x64.zip") && !n.starts_with("cudart")
}

fn asset(a: &Value) -> Option<Asset> {
    let name = a["name"].as_str().filter(|n| windows_vulkan(n))?;
    let url = a["browser_download_url"]
        .as_str()
        .filter(|u| u.starts_with("https://"))?;
    let sha256 = a["digest"]
        .as_str()?
        .strip_prefix("sha256:")
        .filter(|h| is_sha256(h))?;
    Some(Asset {
        name: name.into(),
        url: url.into(),
        size: a["size"].as_u64()?,
        sha256: sha256.into(),
    })
}

fn release(r: &Value) -> Option<Release> {
    let tag = r["tag_name"]
        .as_str()
        .filter(|t| (1..=40).contains(&t.len()))?;
    let date = r["published_at"]
        .as_str()
        .and_then(|d| d.get(..10))
        .unwrap_or_default();
    let asset = r["assets"]
        .as_array()
        .and_then(|l| l.iter().find_map(asset));
    Some(Release {
        tag: tag.into(),
        date: date.into(),
        asset,
    })
}

/// The releases of one answer, drafts left out.
pub fn parse_releases(body: &str) -> Result<Vec<Release>, String> {
    let list: Vec<Value> = serde_json::from_str(body).map_err(|_| "unexpected answer")?;
    let out: Vec<Release> = list
        .iter()
        .filter(|r| r["draft"] != true)
        .filter_map(release)
        .take(100)
        .collect();
    if out.is_empty() {
        return Err("the answer lists no release".into());
    }
    Ok(out)
}

/// The number of a tag or an installed version: `v1.9.6` and `1.9.5 (tested build)` give the dotted number, `b12670`
/// and `build 12569` the build. `build`: only a `b<digits>` tag counts, otherwise only a dotted version, so
/// whisper.cpp's `b5907` binaries and llama.cpp's `v1.0.0` are never compared with the other scheme.
pub fn number(s: &str, build: bool) -> Option<&str> {
    let s = s.trim();
    let rest = match build {
        true => s.strip_prefix("build ").or_else(|| s.strip_prefix('b'))?,
        false => s.strip_prefix('v').unwrap_or(s),
    };
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || (!build && c == '.')))
        .unwrap_or(rest.len());
    let n = rest[..end].trim_end_matches('.');
    (!n.is_empty()).then_some(n)
}

/// Installed version against the releases of one source.
fn verdict(installed: Option<&str>, build: bool, list: Result<Vec<Release>, String>) -> Verdict {
    let releases = match list {
        Ok(l) => l,
        Err(e) => {
            return Verdict {
                state: "error",
                text: format!("Could not check: {e}"),
                releases: vec![],
            }
        }
    };
    let newest = releases
        .iter()
        .filter_map(|r| Some((number(&r.tag, build)?, r)))
        .max_by(|a, b| compare_versions(a.0, b.0));
    let known = installed
        .filter(|v| !v.starts_with("unknown"))
        .and_then(|v| number(v, build));
    let (state, text) = match (newest, known) {
        (None, _) => (
            "unknown",
            format!(
                "No release with a comparable version among the latest {}.",
                releases.len()
            ),
        ),
        (Some((last, r)), have) => {
            let name = if r.date.is_empty() {
                r.tag.clone()
            } else {
                format!("{} ({})", r.tag, r.date)
            };
            match have {
                None => (
                    "unknown",
                    format!("Latest release: {name}. The installed version is unknown."),
                ),
                Some(h) if compare_versions(last, h) == Ordering::Greater => {
                    ("newer", format!("Newer version available: {name}"))
                }
                Some(_) => ("ok", "Up to date".into()),
            }
        }
    };
    Verdict {
        state,
        text,
        releases,
    }
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date.
fn day_number(date: &str) -> Option<i64> {
    let mut p = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}

/// llama.cpp builds one release per commit: offer only builds at least 7 days old (broken ones are superseded by
/// then), the newest of each ISO week, five at most. `today`: days since 1970-01-01.
pub fn soaked(list: Vec<Release>, today: i64) -> Vec<Release> {
    let mut weeks: Vec<(i64, i64, Release)> = Vec::new();
    for r in list {
        let Some(day) = day_number(&r.date).filter(|d| today - d >= 7) else {
            continue;
        };
        let week = (day + 3).div_euclid(7); // Monday-based; 1970-01-01 was a Thursday
        match weeks.iter_mut().find(|w| w.0 == week) {
            Some(w) if w.1 < day => *w = (week, day, r),
            Some(_) => {}
            None => weeks.push((week, day, r)),
        }
    }
    weeks.sort_by_key(|w| std::cmp::Reverse((w.0, w.1)));
    weeks.into_iter().take(5).map(|w| w.2).collect()
}

fn look(url: &str) -> Result<Vec<Release>, String> {
    parse_releases(&fetch::get_small(url, CAP)?)
}

/// Both lookups, one request each. `engine`: the whisper.cpp version in use, `runtime`: the llama.cpp build.
pub fn check(engine: Option<&str>, runtime: Option<&str>, at: u64) -> Upstream {
    Upstream {
        at,
        engine: verdict(engine, false, look(ENGINE)),
        runtime: verdict(
            runtime,
            true,
            look(RUNTIME).and_then(|l| {
                match soaked(l, i64::try_from(at / 86_400_000).unwrap_or(0)) {
                    l if l.is_empty() => Err("no build is a week old yet".into()),
                    l => Ok(l),
                }
            }),
        ),
    }
}

/// "build 12569" out of `llama-server --version`; `None` when it does not say.
pub fn build_of(text: &str) -> Option<String> {
    let rest = &text[text.find("build ")? + 6..];
    let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!n.is_empty()).then(|| format!("build {n}"))
}

/// The build of the llama-server in `dir` (`--version`, about 70 ms).
pub fn llama_build(dir: &std::path::Path) -> Option<String> {
    let mut cmd = std::process::Command::new(dir.join("llama-server.exe"));
    cmd.arg("--version");
    crate::core::platform::hide_console(&mut cmd);
    let out = cmd.output().ok()?;
    build_of(&format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// Recorded 2026-11-24 from `releases?per_page=6` (whisper.cpp) and `?per_page=3` of the same (llama.cpp), the
    /// Windows assets only; the shape is GitHub's own.
    const WHISPER: &str = include_str!("fixtures/whisper-releases.json");
    const LLAMA: &str = include_str!("fixtures/llama-releases.json");

    /// One-shot local server: answers `body` and keeps the request head.
    fn serve(body: Vec<u8>) -> (String, Arc<Mutex<String>>) {
        super::fetch::tests::allow_local(true);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/releases",
            l.local_addr().unwrap().port()
        );
        let head = Arc::new(Mutex::new(String::new()));
        let seen = head.clone();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else { return };
            let mut r = std::io::BufReader::new(s.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                seen.lock().unwrap().push_str(&line);
            }
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(&body);
        });
        (url, head)
    }

    fn rel(tag: &str) -> Release {
        Release {
            tag: tag.into(),
            date: "2026-11-23".into(),
            asset: None,
        }
    }

    #[test]
    fn llama_builds_are_soaked_and_one_per_week() {
        let r = |tag: &str, date: &str| Release {
            tag: tag.into(),
            date: date.into(),
            asset: None,
        };
        // 2026-11-25 is a Wednesday; 2026-11-16..22 is one ISO week, 11-09..15 the one before.
        let today = day_number("2026-11-25").unwrap();
        let got = soaked(
            vec![
                r("b9", "2026-11-25"),
                r("b8", "2026-11-19"), // 6 days: too young
                r("b7", "2026-11-18"),
                r("b6", "2026-11-17"),
                r("b5", "2026-11-15"), // Sunday: previous week
                r("b4", "2026-11-09"),
                r("b3", "2026-11-02"),
                r("b2", "2026-10-26"),
                r("b1", "2026-10-19"),
                r("b0", "2026-10-12"),
            ],
            today,
        );
        let tags: Vec<_> = got.iter().map(|x| x.tag.as_str()).collect();
        assert_eq!(tags, ["b7", "b5", "b3", "b2", "b1"]);
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert!(soaked(vec![r("b9", "2026-11-25")], today).is_empty());
    }

    #[test]
    fn recorded_answers_parse() {
        let w = parse_releases(WHISPER).unwrap();
        let tags: Vec<_> = w.iter().map(|r| r.tag.as_str()).collect();
        assert_eq!(
            tags,
            ["v1.9.6", "b5907", "v1.9.5", "b5454", "v1.9.4", "b5130"]
        );
        assert_eq!(w[0].date, "2026-11-23");
        // whisper.cpp publishes Windows zips (CPU, CUDA, OpenCL, BLAS) but no Vulkan one: no asset at all.
        assert!(w.iter().all(|r| r.asset.is_none()));
        let l = parse_releases(LLAMA).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(
            (l[0].tag.as_str(), l[0].date.as_str()),
            ("b12671", "2026-11-24")
        );
        // llama.cpp: the Vulkan x64 zip with the URL, size and sha256 digest GitHub reports (not the arm64 zip).
        let a = l[0].asset.as_ref().unwrap();
        assert_eq!(a.name, "llama-b12671-bin-win-vulkan-x64.zip");
        assert_eq!(a.url, "https://github.com/ggml-org/llama.cpp/releases/download/b12671/llama-b12671-bin-win-vulkan-x64.zip");
        assert_eq!(a.size, 39041005);
        assert_eq!(
            a.sha256,
            "08b76a24dc2faaa8c38f2a4204ef7fd74c748f9ba43284ba90b442f341465001"
        );
        assert!(l
            .iter()
            .all(|r| r.asset.as_ref().is_some_and(|a| a.name.contains(&r.tag))));
        assert!(
            parse_releases("<html>").is_err()
                && parse_releases("[]").is_err()
                && parse_releases("{}").is_err()
        );
    }

    #[test]
    fn an_asset_needs_https_and_a_digest_and_drafts_are_skipped() {
        let a = |digest: &str, url: &str| serde_json::json!({"name": "llama-b1-bin-win-vulkan-x64.zip", "size": 5, "digest": digest, "browser_download_url": url});
        let ok = "sha256:".to_string() + &"a".repeat(64);
        assert!(asset(&a(&ok, "https://github.com/x.zip")).is_some());
        assert!(
            asset(&a("", "https://github.com/x.zip")).is_none(),
            "no digest, no asset"
        );
        assert!(asset(&a("sha256:abc", "https://github.com/x.zip")).is_none());
        assert!(asset(&a(&ok, "http://github.com/x.zip")).is_none());
        let body = r#"[{"tag_name":"b9","draft":true,"published_at":"2026-01-01T00:00:00Z"},{"tag_name":"b8","published_at":"2026-01-01T00:00:00Z"}]"#;
        assert_eq!(parse_releases(body).unwrap().len(), 1);
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        let v = |have: &str, tags: &[&str], build| {
            verdict(Some(have), build, Ok(tags.iter().map(|t| rel(t)).collect()))
        };
        assert_eq!(v("1.9.5", &["v1.9.6"], false).state, "newer");
        assert_eq!(v("1.9.6", &["v1.9.6"], false).state, "ok");
        assert_eq!(
            v(
                "1.9.5 (tested build)",
                &["v1.9.4", "v1.10.0", "v1.9.6"],
                false
            )
            .state,
            "newer",
            "1.10 is above 1.9, whatever the order"
        );
        assert_eq!(
            v("1.10.0", &["v1.9.6"], false).state,
            "ok",
            "a build ahead of the release is not old"
        );
        assert_eq!(v("build 12569", &["b12570"], true).state, "newer");
        assert_eq!(
            v("build 12569", &["b9999"], true).state,
            "ok",
            "9999 is below 12569"
        );
        assert_eq!(v("build 12569", &["b12569"], true).text, "Up to date");
        assert_eq!(
            v("1.9.5", &["v1.9.6"], false).text,
            "Newer version available: v1.9.6 (2026-11-23)"
        );
        // The other scheme's tags are never compared: b5907 is a whisper.cpp binary build, v1.0.0 a llama.cpp stable.
        assert_eq!(
            v("1.9.5", &["b5907", "v1.9.6"], false).text,
            "Newer version available: v1.9.6 (2026-11-23)"
        );
        let t = v("build 12569", &["v1.0.0"], true);
        assert_eq!(t.state, "unknown");
        assert!(
            t.text.contains("No release with a comparable version"),
            "{}",
            t.text
        );
        // The recorded answers against what runs here.
        let r = verdict(Some("build 12569"), true, parse_releases(LLAMA));
        assert_eq!(
            (r.state, r.text.as_str()),
            ("newer", "Newer version available: b12671 (2026-11-24)")
        );
        assert_eq!(r.releases.len(), 3);
        let e = verdict(Some("1.9.5 (tested build)"), false, parse_releases(WHISPER));
        assert_eq!(
            (e.state, e.text.as_str()),
            ("newer", "Newer version available: v1.9.6 (2026-11-23)")
        );
        // An engine of unknown make: say what is out there, claim nothing about this one.
        let u = verdict(
            Some("unknown (tested with 1.9.5)"),
            false,
            parse_releases(WHISPER),
        );
        assert!(
            u.state == "unknown" && u.text.contains("v1.9.6"),
            "{}",
            u.text
        );
        assert_eq!(verdict(None, true, parse_releases(LLAMA)).state, "unknown");
    }

    #[test]
    fn llama_build_comes_from_the_version_text() {
        let text = "version: 1.0.0-dev (build 12569, commit 4c4a0f0a4)\nbuilt with Clang 22.1.8 for Windows x86_64";
        assert_eq!(build_of(text).as_deref(), Some("build 12569"));
        assert_eq!(build_of("nothing here"), None);
    }

    #[test]
    fn the_request_is_plain_and_the_answer_is_read() {
        let (url, head) = serve(WHISPER.as_bytes().to_vec());
        assert_eq!(look(&url).unwrap()[0].tag, "v1.9.6");
        let head = head.lock().unwrap().to_ascii_lowercase();
        assert!(head.contains("user-agent: trisprflowlite\r\n"), "{head}");
        for secret in ["authorization", "cookie", "x-github"] {
            assert!(!head.contains(secret), "{secret} in {head}");
        }
    }

    #[test]
    fn an_oversized_answer_is_refused_not_cut() {
        let mut big =
            br#"[{"tag_name":"v9.9.9","published_at":"2026-01-01T00:00:00Z","body":""#.to_vec();
        big.resize(CAP as usize + 10, b'x');
        big.extend_from_slice(b"\"}]");
        let (url, _) = serve(big);
        let e = look(&url).unwrap_err();
        assert!(e.contains("larger than"), "{e}");
        let v = verdict(Some("1.9.5"), false, Err(e));
        assert!(
            v.state == "error" && v.text.starts_with("Could not check: ") && v.releases.is_empty()
        );
    }

    #[test]
    fn offline_and_foreign_sources_give_an_error_line() {
        // Nothing listens on this port: a refused connection is an error text, not a panic.
        super::fetch::tests::allow_local(true);
        let e = look("http://127.0.0.1:9/releases").unwrap_err();
        assert!(e.starts_with("no connection"), "{e}");
        // Plain HTTP to a real host is refused before anything is sent.
        assert!(look("http://api.github.com/x")
            .unwrap_err()
            .contains("HTTPS"));
        let v = verdict(Some("1.9.5"), false, Err(e));
        assert_eq!(
            (v.state, v.text.as_str()),
            (
                "error",
                "Could not check: no connection (Connection Failed)"
            )
        );
    }

    #[test]
    fn a_body_that_never_ends_stops_at_the_cap() {
        // A server that sends more than it announced (no Content-Length) is still cut at the cap.
        super::fetch::tests::allow_local(true);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/x", l.local_addr().unwrap().port());
        std::thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else { return };
            let mut buf = [0u8; 512];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
            let chunk = vec![b'x'; 64 * 1024];
            for _ in 0..200 {
                if s.write_all(&chunk).is_err() {
                    break;
                }
            }
        });
        assert!(look(&url).unwrap_err().contains("larger than"));
    }
}
