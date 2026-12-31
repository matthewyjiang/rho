//! Where an HTTP server says what it does: a server of its own process on
//! its stderr, which its service manager keeps, and the ones the daemon
//! runs in the daemon's log, as an auto-started daemon's stderr goes
//! nowhere.

use std::{fmt, io::Write as _};

/// One server's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServerLog {
    /// The process's stderr, each line starting with the server's name,
    /// such as `rho daemon serve`.
    Stderr(&'static str),
    /// The daemon's log.
    Daemon,
}

impl ServerLog {
    /// Something that went as it should.
    pub(crate) fn info(self, line: fmt::Arguments<'_>) {
        match self {
            Self::Stderr(server) => say(server, line),
            Self::Daemon => tracing::info!(target: "rho_coding_agent::app::server_log", "{line}"),
        }
    }

    /// Something refused or failed.
    pub(crate) fn warn(self, line: fmt::Arguments<'_>) {
        match self {
            Self::Stderr(server) => say(server, line),
            Self::Daemon => tracing::warn!(target: "rho_coding_agent::app::server_log", "{line}"),
        }
    }
}

/// Writes `line` to stderr. Unlike `eprintln!`, it does not panic once
/// stderr is closed, which would cut short the connection it is about.
fn say(server: &str, line: fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr().lock(), "{server}: {line}");
}
