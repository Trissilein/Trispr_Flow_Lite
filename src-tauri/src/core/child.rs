//! What the server children have in common (`whisper-server` in
//! `engine.rs`, `llama-server` in the refinement module): a port, a hidden
//! start with output into a log file inside the app's Job Object, and the
//! last log lines for an error message.

use crate::core::{errors, platform};
use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// `preferred` when it is free, else (and for 0) any free port.
pub fn free_port(preferred: u16) -> u16 {
    if preferred != 0 && TcpListener::bind(("127.0.0.1", preferred)).is_ok() {
        return preferred;
    }
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(preferred)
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
