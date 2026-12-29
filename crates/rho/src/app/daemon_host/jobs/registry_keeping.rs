//! Writing job records as each says it is kept ([`Keeping`]), and forgetting
//! the job of a session that was reopened and unloaded again unused.

use std::sync::atomic::Ordering;

use super::{JobRegistry, RegisterError};
use crate::app::daemon_host::jobs::{JobId, JobRecord, JobStore, Keeping};

/// Has `record`, which just changed, written, unless it is kept in memory
/// alone. A change is a use: a record kept [`Keeping::OnceUsed`] is kept for
/// good from here on. One that cannot be written still applies in memory: the
/// job goes on, and its next change writes the file.
///
/// The disk has it only a moment later. Before anyone is told what it promises,
/// let go of the jobs' lock and call [`JobRegistry::wait_saved`].
pub(super) fn persist(store: &JobStore, record: &mut JobRecord) {
    store.tell(record);
    match record.keeping {
        Keeping::MemoryOnly => return,
        Keeping::OnceUsed => record.keeping = Keeping::Stored,
        Keeping::Stored => {}
    }
    store.change(record);
}

impl JobRegistry {
    /// Saves `record` ahead of [`Self::add`], which a caller does under a lock
    /// of its own.
    pub(in crate::app::daemon_host) fn save_new(
        &self,
        record: &JobRecord,
    ) -> Result<(), RegisterError> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(RegisterError::Closed);
        }
        let in_memory = record.parent.as_ref().is_some_and(|parent| {
            let jobs = self.lock();
            let parent = jobs.get(parent);
            parent.is_some_and(|parent| parent.keeping == Keeping::MemoryOnly)
        });
        if record.keeping != Keeping::Stored || in_memory {
            return Ok(());
        }
        Ok(self.store.write(record)?)
    }

    /// See [`JobStore::limit_waits`].
    pub(in crate::app::daemon_host) fn limit_waits(&self, until: std::time::Instant) {
        self.store.limit_waits(until);
    }

    /// Has each flush of a record's file run `flushing` first.
    #[cfg(test)]
    pub(in crate::app::daemon_host) fn on_flush(
        &self,
        flushing: impl Fn() + Send + Sync + 'static,
    ) {
        self.store.writer.on_flush(flushing);
    }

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
