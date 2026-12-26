//! Writing job records as each says it is kept ([`Keeping`]), and forgetting
//! the job of a session that was reopened and unloaded again unused.

use std::borrow::Cow;

use super::{gone::clear_text, JobRegistry};
use crate::app::daemon_host::jobs::{
    writer::{RecordWriter, Saved},
    JobId, JobRecord, Keeping, Presence,
};

/// Queues `record`, which just changed, for its file, unless it is kept in
/// memory alone. A change is a use: a record kept [`Keeping::OnceUsed`] is
/// kept for good from here on. A change that cannot be written still applies
/// in memory: the job goes on, and its next change writes the file again;
/// until then a restarted daemon sees the job one step behind.
pub(super) fn persist(store: &RecordWriter, record: &mut JobRecord) {
    if let Some(written) = written(record) {
        store.write(&written);
    }
}

/// [`persist`], and how the write ends.
pub(super) fn save(store: &RecordWriter, record: &mut JobRecord) -> Saved {
    match written(record) {
        Some(written) => store.save(&written),
        // Kept in memory alone, or its file's removal is on its way.
        None => store.saved(&record.id),
    }
}

/// What the file of `record`, which just changed, says, if it has one: the
/// job ended, once its turn's end is on its way to disk
/// ([`JobRecord::end_ahead`]), so no change made before the job records that
/// end puts it back in the turn. A deleted session's job says nothing of the
/// session's text, whatever was recorded since.
fn written(record: &mut JobRecord) -> Option<Cow<'_, JobRecord>> {
    match record.keeping {
        Keeping::MemoryOnly | Keeping::Removing => return None,
        Keeping::OnceUsed | Keeping::Stored => record.keeping = Keeping::Stored,
    }
    if record.presence == Presence::Deleted {
        clear_text(record);
    }
    let Some(ahead) = record.end_ahead.clone() else {
        return Some(Cow::Borrowed(record));
    };
    let mut ended = record.clone();
    // Never refused: the job is in the turn until it records an end, which
    // drops this one.
    let _ = ahead.apply_to(&mut ended);
    Some(Cow::Owned(ended))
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
