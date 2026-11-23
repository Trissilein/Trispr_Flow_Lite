//! What the server children have in common (`whisper-server` in
//! `engine.rs`, `llama-server` in the refinement module): a port, a hidden
//! start with output into a log file inside the app's Job Object, and the
//! last log lines for an error message, and llama-server's health check.

use crate::core::{errors, platform};
use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// `preferred` when it is free, else (and for 0) any free port. When the
/// system gives none the error says so: a child must not start on port 0.
pub fn free_port(preferred: u16) -> Result<u16, String> {
    pick_port(preferred, |p| {
        TcpListener::bind(("127.0.0.1", p))
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
    })
}

/// `bind(p)`: the port a listener on `p` got (0 asks the system).
fn pick_port(preferred: u16, bind: impl Fn(u16) -> std::io::Result<u16>) -> Result<u16, String> {
    if preferred != 0 && bind(preferred).is_ok() {
        return Ok(preferred);
    }
    match bind(0) {
        Ok(p) if p != 0 => Ok(p),
        Ok(_) => Err("No free local port for the server.".into()),
        Err(e) => Err(errors::io_message("No free local port for the server", &e)),
    }
}

/// True when the only program that listens on `port` is `pid`: the child that
/// bound it, not another program that was faster. Nothing listens yet: false.
pub fn owns_port(pid: u32, port: u16) -> bool {
    let owners = platform::tcp_listeners(port);
    !owners.is_empty() && owners.iter().all(|&p| p == pid)
}

/// `llama-server` answers `/health` with 200.
pub fn health_ok(port: u16) -> bool {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(500))
        .build()
        .get(&format!("http://127.0.0.1:{port}/health"))
        .call()
        .is_ok_and(|r| r.status() == 200)
}

/// Start `cmd` without a console, stdin closed, stdout and stderr into the
/// file `log` (folder created), tied to the app (it dies with it). Errors
/// are "`<name>` log could not be written: …" or "`<name>` could not
/// start: …" with an English cause (`errors::io_message`).
pub fn spawn_logged(mut cmd: Command, log: &Path, name: &str) -> Result<Child, String> {
    if let Some(dir) = log.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let no_log = |e| errors::io_message(&format!("{name} log could not be written"), &e);
    let file = std::fs::File::create(log).map_err(no_log)?;
    cmd.stdin(Stdio::null())
        .stdout(file.try_clone().map_err(no_log)?)
        .stderr(file);
    platform::hide_console(&mut cmd);
    let child = cmd
        .spawn()
        .map_err(|e| errors::io_message(&format!("{name} could not start"), &e))?;
    platform::assign_to_job(&child);
    Ok(child)
}

/// The last three non-empty lines of a log file, joined with " | ".
pub fn log_tail(path: &Path) -> String {
    let mut s = String::new();
    if let Ok(mut f) = std::fs::File::open(path) {
        let _ = f.read_to_string(&mut s);
    }
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listener_is_owned_by_the_process_that_bound_it() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let me = std::process::id();
        assert_eq!(platform::tcp_listeners(port), vec![me]);
        assert!(owns_port(me, port));
        assert!(!owns_port(me + 1, port), "another program's port");
        drop(l);
        assert!(!owns_port(me, port), "nothing listens any more");
    }

    #[test]
    fn no_free_port_is_an_error_not_port_zero() {
        let none = |_| Err(std::io::Error::from(std::io::ErrorKind::AddrInUse));
        assert!(pick_port(0, none).is_err());
        assert!(
            pick_port(8190, none).is_err(),
            "not the busy preferred one either"
        );
        assert_eq!(pick_port(8190, Ok), Ok(8190));
        assert_eq!(
            pick_port(8190, |p| if p == 0 {
                Ok(5555)
            } else {
                Err(std::io::ErrorKind::AddrInUse.into())
            }),
            Ok(5555)
        );
        assert!(free_port(0).is_ok_and(|p| p != 0));
    }
}
