//! Where an HTTP server says what it does: a server of its own process on
//! its stderr, which its service manager keeps, and the ones the daemon
//! runs in the daemon's log, as an auto-started daemon's stderr goes
//! nowhere.

use std::fmt;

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
            Self::Stderr(server) => eprintln!("{server}: {line}"),
            Self::Daemon => tracing::info!("{line}"),
        }
    }

    /// Something refused or failed.
    pub(crate) fn warn(self, line: fmt::Arguments<'_>) {
        match self {
            Self::Stderr(server) => eprintln!("{server}: {line}"),
            Self::Daemon => tracing::warn!("{line}"),
        }
    }
}
