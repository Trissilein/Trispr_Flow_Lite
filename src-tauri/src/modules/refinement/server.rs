//! `llama-server` as a child process, the same way `core/engine.rs` runs
//! `whisper-server`: lazy start, own port, Job Object, stop after an idle
//! timeout so VRAM returns to 0. The idle watcher thread exists only while
//! the server runs. The state lock is never held while waiting for the
//! server, so `status` always answers.

use super::config::{self, Config, Paths};
use crate::core::events::Event;
use crate::core::platform;
use crate::modules::ModuleContext;
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Next to whisper-server (8231) and the old app (8178).
const PREFERRED_PORT: u16 = 8232;
/// Cold start loads the model from disk; the first start after a reboot is the slow one.
const START_TIMEOUT: Duration = Duration::from_secs(120);
/// Time-outs in a row after which the server is restarted (old app: recovery
/// ladder). A time-out alone proves little: a cold model or a long text may
/// miss the deadline on a healthy server.
const RESTART_AFTER_FAILURES: u32 = 3;

/// A failure that a healthy server does not produce: refused or broken
/// connection, a 5xx answer, an unreadable answer. After a graphics driver
/// update (GPU device lost) the server stays up but answers like this, so it
/// is restarted at once instead of after three dictations; the dictation
/// itself falls back to the raw text as before.
fn broken_server(e: &str) -> bool {
    e.starts_with("refinement request failed")
        || e.starts_with("refinement HTTP 5")
        || e.starts_with("refinement answer:")
}

/// Where a running server answers.
#[derive(Clone, Debug, PartialEq)]
pub struct Conn {
    pub port: u16,
    pub api_key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Stopped,
    Starting,
    Running,
}

#[derive(Default)]
struct Inner {
    child: Option<Child>,
    key: Option<Paths>,
    conn: Option<Conn>,
    ready: bool,
    last_used: Option<Instant>,
    busy: usize,
    generation: u64,
    failures: u32,
    last_error: Option<String>,
}

#[derive(Default)]
pub struct Server {
    inner: Mutex<Inner>,
    /// Serialises starts: a second caller waits and then finds the server up.
    start: Mutex<()>,
    wake: Condvar,
}

impl Server {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> RunState {
        let g = self.lock();
        match (&g.child, g.ready) {
            (None, _) => RunState::Stopped,
            (Some(_), false) => RunState::Starting,
            (Some(_), true) => RunState::Running,
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.lock().last_error.clone()
    }

    /// Remember a failure and tell the user once per distinct message.
    fn fail(&self, ctx: &ModuleContext, message: String) -> String {
        let fresh = {
            let mut g = self.lock();
            let fresh = g.last_error.as_deref() != Some(message.as_str());
            g.last_error = Some(message.clone());
            fresh
        };
        if fresh {
            ctx.bus.publish(Event::Error {
                stage: "refinement".into(),
                message: message.clone(),
            });
        }
        message
    }

    /// Port of a running, ready server. Blocks while it starts.
    pub fn ensure_running(
        &'static self,
        ctx: &ModuleContext,
        cfg: &Config,
    ) -> Result<Conn, String> {
        #[cfg(test)]
        if let Some(c) = tests::override_conn() {
            return Ok(c);
        }
        let paths = config::resolve_paths(cfg);
        let _start = self.start.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut g = self.lock();
            g.last_used = Some(Instant::now());
            let alive = g
                .child
                .as_mut()
                .map(|c| matches!(c.try_wait(), Ok(None)))
                .unwrap_or(false);
            if alive && g.ready && g.key.as_ref() == Some(&paths) {
                if let Some(conn) = g.conn.clone() {
                    return Ok(conn);
                }
            }
            if g.child.is_some() {
                log::info!("refinement: restarting (exited or paths changed)");
                Self::kill(&mut g);
            }
        }
        config::check_paths(&paths).map_err(|e| self.fail(ctx, e))?;
        let conn = Conn {
            port: free_port(),
            api_key: random_key(),
        };
        let log_dir = ctx.data_dir.join("logs");
        let log_path = log_dir.join("llama-server.log");
        let _ = std::fs::create_dir_all(&log_dir);
        let log_file = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&paths.exe);
        cmd.arg("-m")
            .arg(&paths.model)
            .args(["--host", "127.0.0.1", "--port", &conn.port.to_string()])
            .args(["--api-key", &conn.api_key])
            // Same flags as the M10 measurement: one slot, all layers on the GPU, no thinking.
            .args(["-c", "4096", "--parallel", "1", "-ngl", "99"])
            .args(["--reasoning-budget", "0", "--no-webui"])
            .current_dir(paths.exe.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::null())
            .stdout(log_file.try_clone().map_err(|e| e.to_string())?)
            .stderr(log_file);
        platform::hide_console(&mut cmd);
        let started = Instant::now();
        let child = cmd
            .spawn()
            .map_err(|e| self.fail(ctx, format!("Refinement runtime could not start: {e}")))?;
        platform::assign_to_job(&child);
        log::info!(
            "refinement: started pid {} on port {}",
            child.id(),
            conn.port
        );
        {
            let mut g = self.lock();
            g.child = Some(child);
            g.key = Some(paths);
            g.conn = Some(conn.clone());
            g.ready = false;
        }

        // /health answers 503 while the model loads and 200 when ready.
        loop {
            let exited = {
                let mut g = self.lock();
                match g.child.as_mut() {
                    None => return Err("Refinement runtime was stopped during start.".into()),
                    Some(c) => c.try_wait().ok().flatten(),
                }
            };
            if let Some(status) = exited {
                let msg = format!(
                    "Refinement runtime stopped during start ({status}). Last log lines: {}",
                    log_tail(&log_path)
                );
                Self::kill(&mut self.lock());
                return Err(self.fail(ctx, msg));
            }
            if health_ok(conn.port) {
                break;
            }
            if started.elapsed() > START_TIMEOUT {
                Self::kill(&mut self.lock());
                return Err(self.fail(
                    ctx,
                    "Refinement runtime did not answer within 120 s.".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        log::info!(
            "refinement: listening after {} ms",
            started.elapsed().as_millis()
        );
        // The first request compiles GPU kernels and caches the system prompt.
        if let Err(e) = chat(
            &conn,
            &cfg.active().prompt,
            "Okay, das ist ein kurzer Test.",
            4,
            Duration::from_secs(60),
        ) {
            log::warn!("refinement: warm-up request failed: {e}");
        }
        log::info!(
            "refinement: ready after {} ms",
            started.elapsed().as_millis()
        );
        let generation = {
            let mut g = self.lock();
            if g.child.is_none() {
                return Err("Refinement runtime was stopped during start.".into());
            }
            g.ready = true;
            g.generation += 1;
            g.failures = 0;
            g.last_error = None;
            g.last_used = Some(Instant::now());
            g.generation
        };
        self.spawn_idle_watch(generation, ctx.settings.get().engine_idle_timeout_s);
        Ok(conn)
    }

    /// One chat request with failure counting; the busy mark keeps the idle watcher away.
    pub fn request(
        &self,
        conn: &Conn,
        system: &str,
        user: &str,
        max_tokens: u32,
        timeout: Duration,
    ) -> Result<String, String> {
        self.lock().busy += 1;
        let result = chat(conn, system, user, max_tokens, timeout);
        let mut g = self.lock();
        g.busy -= 1;
        g.last_used = Some(Instant::now());
        match &result {
            Ok(_) => g.failures = 0,
            Err(e) => {
                g.failures += 1;
                if broken_server(e) {
                    log::warn!("refinement: server broken ({e}), restarting it at the next use");
                    g.failures = 0;
                    Self::kill(&mut g);
                } else if g.failures >= RESTART_AFTER_FAILURES {
                    log::warn!(
                        "refinement: {} failures in a row ({e}), restarting server",
                        g.failures
                    );
                    g.failures = 0;
                    Self::kill(&mut g);
                }
            }
        }
        result
    }

    /// Wakes only at the idle deadline; ends with the server.
    fn spawn_idle_watch(&'static self, generation: u64, timeout_s: u32) {
        let timeout = Duration::from_secs(timeout_s as u64);
        std::thread::spawn(move || {
            let mut g = self.lock();
            loop {
                if g.generation != generation || g.child.is_none() {
                    return;
                }
                let idle = g.last_used.map(|t| t.elapsed()).unwrap_or_default();
                if g.busy == 0 && idle >= timeout {
                    log::info!("refinement: idle for {} s, stopping server", idle.as_secs());
                    Self::kill(&mut g);
                    return;
                }
                let wait = timeout.saturating_sub(idle).max(Duration::from_secs(1));
                g = self
                    .wake
                    .wait_timeout(g, wait)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        });
    }

    fn kill(g: &mut Inner) {
        if let Some(mut child) = g.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        g.key = None;
        g.conn = None;
        g.ready = false;
    }

    pub fn stop(&self) {
        Self::kill(&mut self.lock());
        self.wake.notify_all();
    }
}

fn free_port() -> u16 {
    if TcpListener::bind(("127.0.0.1", PREFERRED_PORT)).is_ok() {
        return PREFERRED_PORT;
    }
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(PREFERRED_PORT)
}

/// Per-start key: other programs on this PC cannot use our model server.
fn random_key() -> String {
    let h = |salt: u64| {
        let mut x = RandomState::new().build_hasher();
        x.write_u64(salt);
        x.write_u32(std::process::id());
        x.finish()
    };
    format!("{:016x}{:016x}", h(1), h(2))
}

fn health_ok(port: u16) -> bool {
    matches!(
        ureq::AgentBuilder::new()
            .timeout(Duration::from_millis(500))
            .build()
            .get(&format!("http://127.0.0.1:{port}/health"))
            .call(),
        Ok(r) if r.status() == 200
    )
}

fn log_tail(path: &Path) -> String {
    let mut s = String::new();
    if let Ok(mut f) = std::fs::File::open(path) {
        let _ = f.read_to_string(&mut s);
    }
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" | ")
}

fn timed_out(t: &ureq::Transport) -> bool {
    std::error::Error::source(t)
        .and_then(|s| s.downcast_ref::<std::io::Error>())
        .is_some_and(|e| {
            matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            )
        })
}

/// OpenAI-style chat request, temperature 0, thinking off. Returns the raw answer text.
pub fn chat(
    conn: &Conn,
    system: &str,
    user: &str,
    max_tokens: u32,
    timeout: Duration,
) -> Result<String, String> {
    let body = json!({
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "temperature": 0,
        "max_tokens": max_tokens,
        "stream": false,
        "chat_template_kwargs": {"enable_thinking": false},
    });
    let response = ureq::AgentBuilder::new()
        .timeout(timeout)
        .build()
        .post(&format!(
            "http://127.0.0.1:{}/v1/chat/completions",
            conn.port
        ))
        .set("Authorization", &format!("Bearer {}", conn.api_key))
        .send_json(body);
    let value: Value = match response {
        Ok(r) => r
            .into_json()
            .map_err(|e| format!("refinement answer: {e}"))?,
        // The body of an error answer may echo the request (the dictated text):
        // the error text reaches app.log, so only the code goes into it.
        Err(ureq::Error::Status(code, _)) => return Err(format!("refinement HTTP {code}")),
        // Own words: the system text is localized ("os error 10060").
        Err(ureq::Error::Transport(t)) if timed_out(&t) => {
            return Err("refinement request timed out".into())
        }
        Err(e) => return Err(format!("refinement request failed: {e}")),
    };
    value["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "refinement answer has no text".to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    static OVERRIDE: Mutex<Option<Conn>> = Mutex::new(None);

    /// Tests that point the module at a fake server serialise on this lock.
    pub static SERIAL: Mutex<()> = Mutex::new(());

    /// Body of the last POST each fake server (by port) saw: what was sent to the model.
    static BODIES: Mutex<Vec<(u16, String)>> = Mutex::new(Vec::new());

    pub fn last_body(port: u16) -> String {
        let all = BODIES.lock().unwrap_or_else(|e| e.into_inner());
        all.iter()
            .rev()
            .find(|(p, _)| *p == port)
            .map(|(_, b)| b.clone())
            .unwrap_or_default()
    }

    pub fn override_conn() -> Option<Conn> {
        OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_override(c: Option<Conn>) {
        *OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = c;
    }

    /// Minimal HTTP server: answers every POST with `content` as chat answer
    /// after `delay`, every GET with 200. Counts the POSTs.
    pub fn fake_server(delay: Duration, content: &str) -> (Conn, Arc<AtomicUsize>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let (h, content) = (hits.clone(), content.to_string());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (h, content) = (h.clone(), content.clone());
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap_or(0);
                    let post = line.starts_with("POST");
                    let mut len = 0usize;
                    loop {
                        let mut l = String::new();
                        if reader.read_line(&mut l).unwrap_or(0) == 0 || l.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = l.to_lowercase().strip_prefix("content-length:") {
                            len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    let mut body = vec![0u8; len];
                    let _ = reader.read_exact(&mut body);
                    let reply = if post {
                        BODIES
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((port, String::from_utf8_lossy(&body).into_owned()));
                        h.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(delay);
                        json!({"choices": [{"message": {"content": content}}]}).to_string()
                    } else {
                        "{}".into()
                    };
                    let mut s = stream;
                    let _ = write!(
                        s,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    );
                });
            }
        });
        (
            Conn {
                port,
                api_key: "test".into(),
            },
            hits,
        )
    }

    #[test]
    fn chat_reads_the_answer() {
        let (conn, hits) = fake_server(Duration::ZERO, "Hallo Welt.");
        let out = chat(&conn, "sys", "hallo welt", 16, Duration::from_secs(2)).unwrap();
        assert_eq!(out, "Hallo Welt.");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert!(health_ok(conn.port));
    }

    #[test]
    fn slow_server_ends_at_the_timeout() {
        let (conn, _) = fake_server(Duration::from_millis(1500), "x");
        let t = Instant::now();
        let e = chat(&conn, "sys", "text", 16, Duration::from_millis(200)).unwrap_err();
        assert!(
            t.elapsed() < Duration::from_millis(900),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(e, "refinement request timed out");
    }

    #[test]
    fn dead_port_is_an_error_not_a_hang() {
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let conn = Conn {
            port,
            api_key: "k".into(),
        };
        assert!(chat(&conn, "s", "u", 4, Duration::from_secs(1)).is_err());
        assert!(!health_ok(port));
    }

    #[test]
    fn keys_differ_and_ports_are_free() {
        assert_ne!(random_key(), random_key());
        assert_eq!(random_key().len(), 32);
        let p = free_port();
        assert!(TcpListener::bind(("127.0.0.1", p)).is_ok());
    }

    #[test]
    fn failures_in_a_row_restart_the_server() {
        let server: &'static Server = Box::leak(Box::default());
        let conn = Conn {
            port: 9,
            api_key: "k".into(),
        };
        for _ in 0..RESTART_AFTER_FAILURES {
            assert!(server
                .request(&conn, "s", "u", 4, Duration::from_millis(300))
                .is_err());
        }
        assert_eq!(
            server.lock().failures,
            0,
            "counter restarts after the restart"
        );
        assert_eq!(server.state(), RunState::Stopped);
    }

    /// A server that stays up but answers 500, as after a GPU reset: `chat`
    /// against it, with a live child in the state.
    fn running_with_child(server: &Server) {
        let mut c = Command::new("ping");
        c.args(["-n", "30", "127.0.0.1"]);
        platform::hide_console(&mut c);
        let mut g = server.lock();
        g.child = Some(c.spawn().unwrap());
        g.ready = true;
    }

    fn answering_500() -> Conn {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut len = 0usize;
                loop {
                    let mut l = String::new();
                    if reader.read_line(&mut l).unwrap_or(0) == 0 || l.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = l.to_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let _ = reader.read_exact(&mut vec![0u8; len]);
                let mut s = stream;
                let _ = write!(
                    s,
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                );
            }
        });
        Conn {
            port,
            api_key: "k".into(),
        }
    }

    /// Driver reset: the first broken answer restarts the server (at its
    /// next use), not the third.
    #[test]
    fn a_broken_server_is_restarted_after_the_first_failure() {
        let server: &'static Server = Box::leak(Box::default());
        running_with_child(server);
        assert_eq!(server.state(), RunState::Running);
        let e = server
            .request(&answering_500(), "s", "u", 4, Duration::from_secs(2))
            .unwrap_err();
        assert_eq!(e, "refinement HTTP 500");
        assert_eq!(
            server.state(),
            RunState::Stopped,
            "killed after one failure"
        );
    }

    /// A time-out alone (slow model, long text) keeps the server: only three
    /// in a row restart it.
    #[test]
    fn a_time_out_keeps_the_server() {
        let server: &'static Server = Box::leak(Box::default());
        running_with_child(server);
        let (conn, _) = fake_server(Duration::from_millis(800), "x");
        assert!(server
            .request(&conn, "s", "u", 4, Duration::from_millis(100))
            .is_err());
        assert_eq!(server.state(), RunState::Running);
        assert_eq!(server.lock().failures, 1);
        server.stop();
    }

    #[test]
    fn which_failures_mean_a_broken_server() {
        assert!(broken_server("refinement HTTP 500"));
        assert!(broken_server("refinement HTTP 503"));
        assert!(broken_server(
            "refinement request failed: Connection Failed: Connect error: connection refused"
        ));
        assert!(broken_server("refinement answer: expected value"));
        assert!(!broken_server("refinement request timed out"));
        assert!(!broken_server("refinement HTTP 401"));
        assert!(!broken_server("refinement answer has no text"));
    }

    /// A server that answers 500 and puts `body` into the error, as a model
    /// server may do with the text it was given.
    #[test]
    fn an_error_answer_never_carries_its_body_into_the_error_text() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut len = 0usize;
                loop {
                    let mut l = String::new();
                    if reader.read_line(&mut l).unwrap_or(0) == 0 || l.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = l.to_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let _ = reader.read_exact(&mut vec![0u8; len]);
                let body = r#"{"error":"cannot parse: Wir loeschen die Produktionsdatenbank"}"#;
                let mut s = stream;
                let _ = write!(
                    s,
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let conn = Conn {
            port,
            api_key: "k".into(),
        };
        let e = chat(
            &conn,
            "s",
            "Wir loeschen die Produktionsdatenbank",
            8,
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert_eq!(e, "refinement HTTP 500");
        assert!(!e.contains("Produktionsdatenbank"));
    }
}
