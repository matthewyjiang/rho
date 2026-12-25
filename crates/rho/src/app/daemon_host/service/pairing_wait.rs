//! Keeping the daemon from moving into its service while a person pairs a
//! device or links a machine: the move closes the connection their command
//! waits on.

use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};

use rho_protocol::{Caller, ConnectionId, PAIRING_CODE_TTL_SECS};
use tokio::time::Instant;

/// How long after a pairing or link call the daemon stays: as long as the
/// code such a call mints is good.
const PAIRING_WAIT: Duration = Duration::from_secs(PAIRING_CODE_TTL_SECS);

/// The last call that pairs or links.
#[derive(Default)]
pub(in crate::app::daemon_host) struct PairingWait(Mutex<Option<Last>>);

struct Last {
    at: Instant,
    by: ConnectionId,
}

impl PairingWait {
    /// Notes a call of `caller`'s that pairs or links, or is part of it.
    pub(in crate::app::daemon_host) fn pairs(&self, caller: &Caller) {
        self.note(caller.connection);
    }

    /// Notes that `caller` listed the machines. The connection that paired
    /// last still waits then: `rho machines pair --all` lists them each
    /// second until the last one is awake, which can take hours.
    pub(in crate::app::daemon_host) fn lists(&self, caller: &Caller) {
        let paired = |last: &Last| last.by == caller.connection;
        if self.last().as_ref().is_some_and(paired) {
            self.note(caller.connection);
        }
    }

    /// Whether nobody pairs or links now, as far as the daemon can tell.
    pub(in crate::app::daemon_host) fn is_over(&self) -> bool {
        self.last()
            .as_ref()
            .is_none_or(|last| last.at.elapsed() >= PAIRING_WAIT)
    }

    fn note(&self, by: ConnectionId) {
        let at = Instant::now();
        *self.last() = Some(Last { at, by });
    }

    fn last(&self) -> std::sync::MutexGuard<'_, Option<Last>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "pairing_wait_tests.rs"]
mod tests;
