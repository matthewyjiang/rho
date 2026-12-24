//! Writing job records as each says it is kept ([`Keeping`]), and forgetting
//! the job of a session that was reopened and unloaded again unused.

use std::io;

use super::JobRegistry;
use crate::app::daemon_host::jobs::{JobId, JobRecord, JobStore, Keeping};

/// Writes `record`'s file, if it has one. A transition that cannot be
/// written still applies in memory: the job goes on, and its next transition
/// rewrites the file; until then a restarted daemon sees the job one step
/// behind.
pub(super) fn persist(store: &JobStore, record: &mut JobRecord) {
    if let Err(error) = save(store, record) {
        tracing::error!(job = %record.id, state = %record.state, %error, "could not write job record");
    }
}

/// Writes `record`, which just changed, unless it is kept in memory alone.
/// A change is a use: a record kept [`Keeping::OnceUsed`] is kept for good
/// from here on, even if this write fails.
pub(super) fn save(store: &JobStore, record: &mut JobRecord) -> io::Result<()> {
    match record.keeping {
        Keeping::MemoryOnly => return Ok(()),
        Keeping::OnceUsed => record.keeping = Keeping::Stored,
        Keeping::Stored => {}
    }
    store.write(record)
}

impl JobRegistry {
    /// Forgets job `id`, whose session unloads, if nothing used it since a
    /// reopen registered it ([`Keeping::OnceUsed`]).
    pub(in crate::app::daemon_host) fn forget_unused(&self, id: &JobId) {
        let mut jobs = self.lock();
        let unused = jobs
            .get(id)
            .is_some_and(|record| record.keeping == Keeping::OnceUsed);
        if unused {
            jobs.remove(id);
            self.changed.notify_waiters();
        }
    }
}

#[cfg(test)]
#[path = "registry_keeping_tests.rs"]
mod tests;
