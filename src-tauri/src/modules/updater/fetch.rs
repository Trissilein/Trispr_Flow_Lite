//! Downloads that survive an abort: bytes go to `<downloads>\<sha256>.part`,
//! a restart asks for the rest with an HTTP Range request (or seeks in a
//! `file://` source), and only a complete file with the pinned size and
//! sha256 is handed on. A mismatch deletes the part file.

use super::manifest::FileRef;
use crate::core::errors::io_message;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CHUNK: usize = 256 * 1024;

/// Developer sources (`file://`, plain HTTP to 127.0.0.1, a manifest file
/// path) exist only in builds with the `dev-paths` feature. The installer
/// build (`npm run bundle`) has no such feature: there only HTTPS counts.
pub fn dev_sources() -> bool {
    #[cfg(test)]
    if tests::local_allowed() {
        return true;
    }
    cfg!(feature = "dev-paths")
}

/// HTTPS always; the developer sources only in dev builds.
pub fn url_ok(url: &str) -> bool {
    url.starts_with("https://")
        || (dev_sources() && (url.starts_with("file:///") || url.starts_with("http://127.0.0.1:")))
}

/// HTTPS through Windows' own TLS (schannel): the system certificate store,
/// no bundled root list to keep current. `HTTPS_PROXY` is honoured.
pub fn agent() -> ureq::Agent {
    agent_with(15, 30)
}

/// `agent` with its own connect and read timeouts in seconds.
pub fn agent_with(connect: u64, read: u64) -> ureq::Agent {
    let mut b = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(connect))
        .timeout_read(Duration::from_secs(read))
        .user_agent(concat!("TrisprFlowLite/", env!("CARGO_PKG_VERSION")))
        .try_proxy_from_env(true)
        // Redirects are followed by `get`, which checks every hop.
        .redirects(0);
    match native_tls::TlsConnector::new() {
        Ok(tls) => b = b.tls_connector(std::sync::Arc::new(tls)),
        Err(e) => log::warn!("updater: no TLS connector ({e}); https downloads will fail"),
    }
    b.build()
}

/// `file:///C:/x/y%20z.bin` -> `C:\x\y z.bin` (spaces are the only escape we write).
pub fn file_url_path(url: &str) -> Option<PathBuf> {
    url.strip_prefix("file:///")
        .map(|p| PathBuf::from(p.replace("%20", " ").replace('/', "\\")))
}

/// Small text (a developer manifest): https; in dev builds also
/// local http, `file://` or a plain file path.
pub fn fetch_text(url: &str) -> Result<String, String> {
    let path = !url.contains("://");
    if !(url_ok(url) || (path && dev_sources())) {
        return Err(format!("{url}: only HTTPS sources are allowed"));
    }
    if let Some(p) = file_url_path(url).or_else(|| path.then(|| PathBuf::from(url))) {
        return std::fs::read_to_string(&p).map_err(|e| io_message(&p.display().to_string(), &e));
    }
    let r = get(url, 0).map_err(|e| format!("{url}: {e}"))?;
    let mut s = String::new();
    r.into_reader()
        .take(4 * 1024 * 1024)
        .read_to_string(&mut s)
        .map_err(|e| format!("{url}: {e}"))?;
    Ok(s)
}

/// A small JSON answer for information (the upstream lookup): one GET, short timeouts, no redirect,
/// a generic User-Agent and nothing else about the user. An answer over `cap` bytes is an error, never cut.
pub fn get_small(url: &str, cap: u64) -> Result<String, String> {
    if !url_ok(url) {
        return Err("only HTTPS sources are allowed".into());
    }
    let r = agent_with(6, 8)
        .get(url)
        .set("User-Agent", "TrisprFlowLite")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("HTTP {code}"),
            ureq::Error::Transport(t) => format!("no connection ({})", t.kind()),
        })?;
    let too_big = || format!("the answer is larger than {} KB", cap / 1024);
    if r.status() != 200 {
        return Err(format!("HTTP {}", r.status()));
    }
    if r.header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        > Some(cap)
    {
        return Err(too_big());
    }
    let mut body = Vec::new();
    r.into_reader()
        .take(cap + 1)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() as u64 > cap {
        return Err(too_big());
    }
    String::from_utf8(body).map_err(|_| "the answer is not text".into())
}

/// Bring `part` to the pinned size and verify it. `on` sees the byte count
/// after every chunk; `cancel` stops between chunks (the part file stays).
pub fn download(
    f: &FileRef,
    part: &Path,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(u64),
) -> Result<(), String> {
    if !url_ok(&f.url) {
        return Err(format!("download URL not allowed (HTTPS only): {}", f.url));
    }
    if let Some(dir) = part.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if have > f.size {
        let _ = std::fs::remove_file(part);
        have = 0;
    }
    if have < f.size {
        let (mut src, from) = open(&f.url, have, f.size)?;
        let mut out = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(part)
            .map_err(|e| format!("cannot write {}: {e}", part.display()))?;
        out.set_len(from).map_err(|e| e.to_string())?;
        out.seek(SeekFrom::Start(from)).map_err(|e| e.to_string())?;
        have = from;
        on(have);
        let mut buf = vec![0u8; CHUNK];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let n = match src.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    return Err(format!(
                        "download stopped at {have} of {} bytes ({e}); it resumes from there",
                        f.size
                    ))
                }
            };
            if have + n as u64 > f.size {
                drop(out);
                let _ = std::fs::remove_file(part);
                return Err("download is larger than pinned; deleted".into());
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("cannot write {}: {e}", part.display()))?;
            have += n as u64;
            on(have);
        }
        out.flush().map_err(|e| e.to_string())?;
    }
    if have != f.size {
        return Err(format!(
            "download ended at {have} of {} bytes; it resumes from there",
            f.size
        ));
    }
    let got = sha256_file(part, cancel)?;
    if got != f.sha256 {
        let _ = std::fs::remove_file(part);
        return Err(format!(
            "checksum mismatch (expected {}, got {got}); download deleted",
            f.sha256
        ));
    }
    Ok(())
}

/// The source positioned at `from`, or at 0 when the server ignores Range.
fn open(url: &str, from: u64, size: u64) -> Result<(Box<dyn Read + Send>, u64), String> {
    if let Some(p) = file_url_path(url) {
        let mut file = File::open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        if len != size {
            return Err(format!("{} has {len} bytes, pinned {size}", p.display()));
        }
        file.seek(SeekFrom::Start(from))
            .map_err(|e| e.to_string())?;
        return Ok((Box::new(file), from));
    }
    let r = get(url, from).map_err(|e| format!("download failed: {e}"))?;
    let start = if r.status() == 206 {
        let ok = r
            .header("Content-Range")
            .and_then(|v| v.strip_prefix("bytes "))
            .and_then(|v| v.split('-').next())
            .and_then(|v| v.trim().parse::<u64>().ok())
            == Some(from);
        if !ok {
            return Err("server answered with a different byte range".into());
        }
        from
    } else {
        0
    };
    if let Some(len) = r
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
    {
        if start + len != size {
            return Err(format!(
                "server announces {} bytes, pinned {size}",
                start + len
            ));
        }
    }
    Ok((Box::new(r.into_reader()), start))
}

const MAX_HOPS: usize = 8;

/// GET that follows redirects itself: Hugging Face and GitHub send every
/// download on to a CDN, and each target must pass `url_ok` again (no
/// HTTPS -> HTTP). `from > 0` asks for the rest with Range on every hop.
fn get(url: &str, from: u64) -> Result<ureq::Response, String> {
    let agent = agent();
    let mut current = url.to_string();
    for _ in 0..=MAX_HOPS {
        let mut req = agent.get(&current);
        if from > 0 {
            req = req.set("Range", &format!("bytes={from}-"));
        }
        let r = req.call().map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("HTTP {code}"),
            e => e.to_string(),
        })?;
        if !(300..400).contains(&r.status()) {
            return Ok(r);
        }
        let loc = r.header("Location").ok_or("redirect without a target")?;
        let next = join(&current, loc);
        if !url_ok(&next) {
            return Err(format!("refused redirect to {next} (HTTPS only)"));
        }
        current = next;
    }
    Err(format!("more than {MAX_HOPS} redirects"))
}

/// Target of a `Location` header relative to `base`.
fn join(base: &str, loc: &str) -> String {
    if loc.contains("://") {
        return loc.to_string();
    }
    let scheme_end = base.find("://").map_or(0, |i| i + 3);
    if let Some(rest) = loc.strip_prefix("//") {
        return format!("{}{rest}", &base[..scheme_end]);
    }
    let path_start = base[scheme_end..]
        .find('/')
        .map_or(base.len(), |i| scheme_end + i);
    if loc.starts_with('/') {
        return format!("{}{loc}", &base[..path_start]);
    }
    let dir_end = base
        .rfind('/')
        .filter(|&i| i >= path_start)
        .map_or(base.len(), |i| i + 1);
    let sep = if dir_end == base.len() && !base.ends_with('/') {
        "/"
    } else {
        ""
    };
    format!("{}{sep}{loc}", &base[..dir_end])
}

pub fn sha256_file(path: &Path, cancel: &AtomicBool) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    /// Mini HTTP server for one file. `cut`: the first answer stops after
    /// this many body bytes. `range`: honour Range headers.
    pub struct Server {
        pub url: String,
        pub hits: Arc<AtomicUsize>,
    }

    /// Allow local sources on this test thread, as a dev build does.
    pub fn allow_local(on: bool) {
        ALLOW_LOCAL.with(|c| c.set(on));
    }

    thread_local! {
        static ALLOW_LOCAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub fn local_allowed() -> bool {
        ALLOW_LOCAL.with(|c| c.get())
    }

    /// Also allows local sources on the calling thread (`allow_local`).
    pub fn serve(body: Vec<u8>, cut: Option<usize>, range: bool) -> Server {
        allow_local(true);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/f.bin", l.local_addr().unwrap().port());
        let hits = Arc::new(AtomicUsize::new(0));
        let h2 = hits.clone();
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let Ok(mut s) = stream else { return };
                let n = h2.fetch_add(1, Ordering::SeqCst);
                let mut reader = std::io::BufReader::new(s.try_clone().unwrap());
                let mut from = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = v.trim().trim_end_matches('-').parse().unwrap_or(0);
                    }
                }
                let from = if range { from } else { 0 };
                let rest = &body[from..];
                let head = if from > 0 {
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n",
                        rest.len(),
                        body.len() - 1,
                        body.len()
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        rest.len()
                    )
                };
                let _ = s.write_all(head.as_bytes());
                let send = match cut {
                    Some(c) if n == 0 => &rest[..c.min(rest.len())],
                    _ => rest,
                };
                let _ = s.write_all(send);
                let _ = s.flush();
            }
        });
        Server { url, hits }
    }

    /// Answers every request with a 302 to `location`.
    pub fn redirect_to(location: &str) -> String {
        allow_local(true);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/start", l.local_addr().unwrap().port());
        let location = location.to_string();
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let Ok(mut s) = stream else { return };
                let mut reader = std::io::BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let head = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = s.write_all(head.as_bytes());
            }
        });
        url
    }

    /// Every hop of a redirect chain is checked again: an allowed chain
    /// works, a hop to a source that is not allowed is refused.
    #[test]
    fn redirects_are_checked_hop_by_hop() {
        let body = body();
        let srv = serve(body.clone(), None, true);
        let hop = redirect_to(&srv.url);
        let part = tmp("redirect").join("x.part");
        let no = AtomicBool::new(false);
        download(&file_ref(&hop, &body), &part, &no, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), body);
        // To plain HTTP on another host (what an https -> http hop is in a
        // release build): refused before anything is fetched from there.
        let bad = redirect_to("http://127.0.0.2:9/x.bin");
        let part = tmp("redirect-bad").join("x.part");
        let e = download(&file_ref(&bad, &body), &part, &no, &mut |_| {}).unwrap_err();
        assert!(e.contains("redirect"), "{e}");
        let e = fetch_text(&bad).unwrap_err();
        assert!(e.contains("redirect"), "{e}");
    }

    #[test]
    fn redirect_targets() {
        let hf = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin";
        assert_eq!(join(hf, "/api/x"), "https://huggingface.co/api/x");
        assert_eq!(
            join(hf, "other.bin"),
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/other.bin"
        );
        assert_eq!(join(hf, "//cdn.example/y"), "https://cdn.example/y");
        assert_eq!(join("https://a.example", "b"), "https://a.example/b");
        assert!(url_ok(&join(hf, "https://cas-bridge.xethub.hf.co/z?sig=1")));
        assert!(!url_ok(&join(hf, "http://cdn.example/y")), "HTTPS -> HTTP");
    }

    pub fn sha(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn file_ref(url: &str, body: &[u8]) -> FileRef {
        FileRef {
            url: url.into(),
            size: body.len() as u64,
            sha256: sha(body),
            unpack: "copy".into(),
            name: Some("x.bin".into()),
        }
    }

    pub fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tfl-upd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn body() -> Vec<u8> {
        (0..1_000_000u32).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn resumes_with_range_after_an_abort() {
        let body = body();
        let srv = serve(body.clone(), Some(300_000), true);
        let part = tmp("resume").join("x.part");
        let f = file_ref(&srv.url, &body);
        let no = AtomicBool::new(false);
        let e = download(&f, &part, &no, &mut |_| {}).unwrap_err();
        assert!(e.contains("resumes"), "{e}");
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 300_000);
        let mut first = None;
        download(&f, &part, &no, &mut |n| {
            first.get_or_insert(n);
        })
        .unwrap();
        assert_eq!(
            first,
            Some(300_000),
            "second request continued, not restarted"
        );
        assert_eq!(std::fs::read(&part).unwrap(), body);
        assert_eq!(srv.hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn server_without_range_restarts_cleanly() {
        let body = body();
        let srv = serve(body.clone(), Some(100_000), false);
        let part = tmp("norange").join("x.part");
        let f = file_ref(&srv.url, &body);
        let no = AtomicBool::new(false);
        assert!(download(&f, &part, &no, &mut |_| {}).is_err());
        download(&f, &part, &no, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), body);
    }

    #[test]
    fn wrong_hash_deletes_the_download() {
        let body = body();
        let srv = serve(body.clone(), None, true);
        let part = tmp("hash").join("x.part");
        let mut f = file_ref(&srv.url, &body);
        f.sha256 = "0".repeat(64);
        let e = download(&f, &part, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(e.contains("checksum mismatch"), "{e}");
        assert!(!part.exists());
    }

    #[test]
    fn wrong_size_is_refused_before_writing() {
        let body = body();
        let srv = serve(body.clone(), None, true);
        let part = tmp("size").join("x.part");
        let mut f = file_ref(&srv.url, &body);
        f.size -= 10;
        let e = download(&f, &part, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(e.contains("pinned"), "{e}");
    }

    #[test]
    fn cancel_keeps_the_part_and_file_urls_resume() {
        let body = body();
        let dir = tmp("fileurl");
        let src = dir.join("src file.bin");
        std::fs::write(&src, &body).unwrap();
        let url = format!(
            "file:///{}",
            src.display()
                .to_string()
                .replace('\\', "/")
                .replace(' ', "%20")
        );
        let f = file_ref(&url, &body);
        allow_local(true);
        let part = dir.join("x.part");
        let cancel = AtomicBool::new(false);
        let e = download(&f, &part, &cancel, &mut |n| {
            if n >= 2 * CHUNK as u64 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();
        assert_eq!(e, "cancelled");
        let kept = std::fs::metadata(&part).unwrap().len();
        assert!(kept > 0 && kept < body.len() as u64);
        cancel.store(false, Ordering::Relaxed);
        let mut first = None;
        download(&f, &part, &cancel, &mut |n| {
            first.get_or_insert(n);
        })
        .unwrap();
        assert_eq!(first, Some(kept));
        assert_eq!(std::fs::read(&part).unwrap(), body);
    }

    /// Plain HTTP to localhost and `file://` exist only in dev builds.
    #[test]
    fn local_sources_need_a_dev_build() {
        let body = body();
        let srv = serve(body.clone(), None, true);
        allow_local(false);
        let part = tmp("localpolicy").join("x.part");
        let r = download(
            &file_ref(&srv.url, &body),
            &part,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(r.is_ok(), cfg!(feature = "dev-paths"), "{r:?}");
    }

    /// The one real network test (task W4-COMPONENTS): ggml-tiny.bin from
    /// Hugging Face, aborted after about 20 MB, then resumed with Range.
    /// `TFL_NET_DIR=<folder> cargo test real_https_resume -- --ignored --nocapture`
    #[test]
    #[ignore = "downloads 78 MB from huggingface.co; run once by hand"]
    fn real_https_resume() {
        let dir = PathBuf::from(std::env::var("TFL_NET_DIR").expect("TFL_NET_DIR"));
        let f = FileRef {
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin".into(),
            size: 77_691_713,
            sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21".into(),
            unpack: "copy".into(),
            name: Some("ggml-tiny.bin".into()),
        };
        let part = dir.join("ggml-tiny.part");
        let _ = std::fs::remove_file(&part);
        let cancel = AtomicBool::new(false);
        let t = std::time::Instant::now();
        let e = download(&f, &part, &cancel, &mut |n| {
            if n >= 20_000_000 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();
        let kept = std::fs::metadata(&part).unwrap().len();
        println!(
            "first run: {e} after {kept} bytes, {} ms",
            t.elapsed().as_millis()
        );
        cancel.store(false, Ordering::Relaxed);
        let mut first = None;
        let t = std::time::Instant::now();
        download(&f, &part, &cancel, &mut |n| {
            first.get_or_insert(n);
        })
        .expect("resume");
        println!(
            "second run resumed at {:?}, complete and sha256 ok after {} ms, size {}",
            first,
            t.elapsed().as_millis(),
            std::fs::metadata(&part).unwrap().len()
        );
        assert_eq!(first, Some(kept));
    }
}
