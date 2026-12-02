//! How each MCP server's last start in this process ended, for `rho/mcp/list`
//! to show beside its configuration: a daemon hosts every session of its
//! user, so its process's book covers every session on that daemon.
//!
//! A start is kept with the configuration it started from, and read back
//! only for that configuration, so a server edited since reads as not yet
//! started instead of showing an outcome its old configuration had. Storing
//! or deleting one of its secrets forgets it the same way, since its next
//! start reads them.
//!
//! Sessions record through their `McpSessionOptions`, which hold this
//! process's book unless built with another.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::SystemTime,
};

use rho_protocol::{McpSeenOutcome, McpServerSeen};

use super::config::McpServerConfig;

/// The last start of each server, by identity. Clones share one book.
#[derive(Clone, Default)]
pub(crate) struct McpSightings {
    starts: Arc<Mutex<HashMap<String, Sighting>>>,
}

/// One server's last start.
struct Sighting {
    /// What it started from. May hold literal `env` or `headers` values, as
    /// the session's own config does; it never leaves the process.
    server: McpServerConfig,
    seen: McpServerSeen,
}

impl McpSightings {
    /// This process's book, which sessions record into by default.
    pub(crate) fn process() -> Self {
        static PROCESS: OnceLock<McpSightings> = OnceLock::new();
        PROCESS.get_or_init(Self::default).clone()
    }

    /// Records that the start of `identity` from `server` ended in
    /// `outcome` at `at`, replacing its earlier start.
    pub(crate) fn record(
        &self,
        identity: &str,
        server: &McpServerConfig,
        outcome: McpSeenOutcome,
        at: SystemTime,
    ) {
        let at = at
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.lock().insert(
            identity.to_owned(),
            Sighting {
                server: server.clone(),
                seen: McpServerSeen::new(outcome, at),
            },
        );
    }

    /// Forgets the last start of `identity`, whose stored secrets changed.
    pub(crate) fn forget(&self, identity: &str) {
        self.lock().remove(identity);
    }

    /// How the last start of `identity` ended, when it started from
    /// `server` as configured now.
    pub(crate) fn seen(&self, identity: &str, server: &McpServerConfig) -> Option<McpServerSeen> {
        self.lock()
            .get(identity)
            .filter(|sighting| sighting.server == *server)
            .map(|sighting| sighting.seen.clone())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Sighting>> {
        // A panic while holding it leaves a whole map: each write is one
        // insert.
        self.starts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
