//! What the user reads is our own English sentence, chosen by the kind of
//! error; the text of the system or a library goes only into the log. On a
//! German Windows that text is German ("Das System kann den angegebenen Pfad
//! nicht finden", "os error 10054") and would land in an English interface
//! (overlay, history, flow line).

use std::io::ErrorKind;

/// Short English cause for an I/O error, without the system text.
pub fn io_reason(e: &std::io::Error) -> &'static str {
    match e.kind() {
        ErrorKind::NotFound => "not found",
        ErrorKind::PermissionDenied => "access denied",
        ErrorKind::AlreadyExists => "already exists",
        ErrorKind::TimedOut | ErrorKind::WouldBlock => "no answer in time",
        ErrorKind::ConnectionRefused => "connection refused",
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe => {
            "connection lost"
        }
        ErrorKind::StorageFull => "disk full",
        ErrorKind::ReadOnlyFilesystem => "read-only drive",
        ErrorKind::OutOfMemory => "out of memory",
        ErrorKind::InvalidInput | ErrorKind::InvalidData => "invalid data",
        _ => "system error",
    }
}

/// `"<what>: <cause>"` for the user; the full error goes to the log.
pub fn io_message(what: &str, e: &std::io::Error) -> String {
    log::warn!("{what}: {e}");
    format!("{what}: {}", io_reason(e))
}

/// Short English cause for a failed HTTP request to one of our servers.
pub fn http_reason(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("error answer (HTTP {code})"),
        ureq::Error::Transport(t) => {
            let io = std::error::Error::source(t).and_then(|s| s.downcast_ref::<std::io::Error>());
            match io {
                Some(io) => io_reason(io).to_string(),
                None => match t.kind() {
                    ureq::ErrorKind::ConnectionFailed => "connection refused".into(),
                    _ => "connection failed".into(),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn causes_are_english_whatever_the_system_says() {
        let german = std::io::Error::new(
            ErrorKind::NotFound,
            "Das System kann den angegebenen Pfad nicht finden. (os error 3)",
        );
        assert_eq!(io_reason(&german), "not found");
        let m = io_message("Settings could not be saved", &german);
        assert_eq!(m, "Settings could not be saved: not found");
        assert!(!m.contains("System"));
        for (kind, want) in [
            (ErrorKind::ConnectionReset, "connection lost"),
            (ErrorKind::TimedOut, "no answer in time"),
            (ErrorKind::PermissionDenied, "access denied"),
            (ErrorKind::Other, "system error"),
        ] {
            assert_eq!(io_reason(&std::io::Error::new(kind, "x")), want);
        }
    }

    #[test]
    fn http_causes_never_carry_the_body_or_system_text() {
        // Refused: nothing listens on this port any more.
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let e = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(2))
            .build()
            .get(&format!("http://127.0.0.1:{port}/"))
            .call()
            .unwrap_err();
        let r = http_reason(&e);
        assert!(r.starts_with("connection"), "{r}");
        assert!(r.is_ascii());
    }
}
