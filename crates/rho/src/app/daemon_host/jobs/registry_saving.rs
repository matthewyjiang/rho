//! Jobs added to the registry, and waiting until their records are on disk.

use std::{future::Future, sync::atomic::Ordering};

use super::{
    apply, persist, prompted, reports, save, JobId, JobRecord, JobRegistry, Keeping, KeptReport,
    RegisterError, StarterNotice, WordChange, WorkLeft,
};
use crate::app::daemon_host::jobs::{
    state::TransitionRefused,
    writer::{NewFile, Saved},
    JobEvent, TurnEnd,
};

/// A new job whose file is written, for [`JobRegistry::add`] to list.
/// Dropped instead, its file is removed again.
pub(in crate::app::daemon_host) struct PreparedJob {
    record: Box<JobRecord>,
    /// `None` for a job with no file yet.
    file: Option<NewFile>,
}

/// What a session's job records of its turn's end, beside how it ended (see
/// [`JobRegistry::end_turn`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct TurnEnding {
    pub(in crate::app::daemon_host) outcome: Option<rho_protocol::TurnOutcome>,
    /// The reports the turn made that the job does not keep yet.
    pub(in crate::app::daemon_host) reports: Vec<KeptReport>,
    pub(in crate::app::daemon_host) starter: StarterNotice,
    pub(in crate::app::daemon_host) word: WordChange,
    pub(in crate::app::daemon_host) left: WorkLeft,
}

impl TurnEnding {
    /// Records this on `record`, whose turn just ended.
    pub(super) fn apply_to(self, record: &mut JobRecord) {
        prompted::turn_ended(record, self.left);
        record.outcome = self.outcome;
        reports::keep(record, self.reports);
        if let Some(turn) = record.turn.as_mut() {
            self.starter.record(turn);
        }
        self.word.apply(record);
    }
}

/// How a job's turn under way ends, which the job has yet to record (see
/// [`JobRegistry::end_ahead`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct EndAhead {
    /// Never [`TurnEnd::Interrupted`].
    end: TurnEnd,
    /// `None` for a job other than a session's.
    ending: Option<TurnEnding>,
}

impl EndAhead {
    /// Ends the turn `record` is in so.
    pub(super) fn apply_to(self, record: &mut JobRecord) -> Result<(), TransitionRefused> {
        apply(record, JobEvent::TurnEnded(self.end))?;
        if let Some(ending) = self.ending {
            ending.apply_to(record);
        }
        Ok(())
    }
}

impl JobRegistry {
    /// Writes `record`'s file, unless it or the job that started it is kept
    /// in memory alone, or it is kept [`Keeping::OnceUsed`]. Fails when the
    /// file cannot be written: a job the daemon could not record would vanish
    /// at its next restart. Nobody finds the job before [`Self::add`], so
    /// awaiting this holds up no request that lists or changes jobs.
    pub(in crate::app::daemon_host) fn prepare(
        &self,
        record: JobRecord,
    ) -> impl Future<Output = Result<PreparedJob, RegisterError>> + Send + 'static {
        let queued = self.queue_new(record);
        async move {
            let (prepared, saved) = queued?;
            saved.result().await?;
            Ok(prepared)
        }
    }

    /// Lists `prepared`'s job, unless the daemon began to stop since.
    pub(in crate::app::daemon_host) fn add(
        &self,
        prepared: PreparedJob,
    ) -> Result<(), RegisterError> {
        let mut jobs = self.lock();
        if self.closed.load(Ordering::Relaxed) {
            return Err(RegisterError::Closed);
        }
        let PreparedJob { record, file } = prepared;
        if let Some(file) = file {
            file.keep();
        }
        if record.state.in_progress() {
            self.started.fetch_add(1, Ordering::Relaxed);
        }
        jobs.insert(record.id.clone(), *record);
        self.forget_ended_runs(&mut jobs);
        self.changed.notify_waiters();
        Ok(())
    }

    /// [`Self::prepare`]s and [`Self::add`]s `record`, blocking this thread
    /// for the write. For a caller that cannot await, and holds no lock.
    pub(in crate::app::daemon_host) fn register(
        &self,
        record: JobRecord,
    ) -> Result<(), RegisterError> {
        let (prepared, saved) = self.queue_new(record)?;
        self.store.wait(saved)?;
        self.add(prepared)
    }

    fn queue_new(&self, mut record: JobRecord) -> Result<(PreparedJob, Saved), RegisterError> {
        let mut jobs = self.lock();
        if self.closed.load(Ordering::Relaxed) {
            return Err(RegisterError::Closed);
        }
        let parent = record.parent.as_ref().and_then(|id| jobs.get_mut(id));
        if let Some(parent) = parent {
            match parent.keeping {
                Keeping::MemoryOnly => record.keeping = Keeping::MemoryOnly,
                // The record names it from here on.
                Keeping::OnceUsed => persist(&self.store, parent),
                Keeping::Stored | Keeping::Removing => {}
            }
        }
        let (file, saved) = match record.keeping {
            Keeping::Stored => {
                let (file, saved) = self.store.save_new(&record);
                (Some(file), saved)
            }
            Keeping::MemoryOnly | Keeping::OnceUsed | Keeping::Removing => (None, Saved::nothing()),
        };
        let record = Box::new(record);
        Ok((PreparedJob { record, file }, saved))
    }

    /// Resolves once every change made to job `id` before this call is on
    /// disk, or failed to get there, which is logged. Await it before
    /// answering a request that made one, holding none of the locks a job
    /// list takes: the registry's, the loaded sessions' or a feed's.
    pub(in crate::app::daemon_host) fn saved(
        &self,
        id: &JobId,
    ) -> impl Future<Output = ()> + Send + 'static {
        let saved = self.store.saved(id);
        async move {
            // Logged where it was written; the job goes on in memory.
            let _ = saved.result().await;
        }
    }

    /// [`Self::saved`], for every job that writes `session`.
    pub(in crate::app::daemon_host) fn session_saved(
        &self,
        session: &rho_sdk::SessionId,
    ) -> impl Future<Output = ()> + Send + 'static {
        let jobs: Vec<_> = self
            .lock()
            .values()
            .filter(|record| record.subject.session() == Some(session))
            .map(|record| record.id.clone())
            .collect();
        self.all_saved(&jobs)
    }

    /// [`Self::saved`], for each of `jobs`.
    pub(super) fn all_saved(&self, jobs: &[JobId]) -> impl Future<Output = ()> + Send + 'static {
        let saved: Vec<_> = jobs.iter().map(|id| self.saved(id)).collect();
        async move {
            for saved in saved {
                saved.await;
            }
        }
    }

    /// Puts on disk that job `id`'s turn ended as `end`, though the job stays
    /// in the turn, for a caller about to tell clients that it ended: a daemon
    /// that dies right after they heard then finds the end. For a session's
    /// turn, `ending` is all that [`Self::end_turn`] will record, so the end
    /// is never on disk without what it owes. Until the job records an end,
    /// every write of it says this one, and so does the daemon's stop. A turn
    /// that stop interrupts is told to nobody, and written only then.
    pub(in crate::app::daemon_host) fn end_ahead(
        &self,
        id: &JobId,
        end: &TurnEnd,
        ending: Option<TurnEnding>,
    ) -> impl Future<Output = ()> + Send + 'static {
        let saved = self.queue_end(id, end, ending);
        async move {
            // Logged where it was written; the job goes on in memory.
            let _ = saved.unwrap_or_else(Saved::nothing).result().await;
        }
    }

    fn queue_end(&self, id: &JobId, end: &TurnEnd, ending: Option<TurnEnding>) -> Option<Saved> {
        // Queued under the lock, so no later change lands before it.
        let mut jobs = self.lock();
        let record = jobs.get_mut(id)?;
        if *end == TurnEnd::Interrupted
            || record.keeping != Keeping::Stored
            || !record.state.in_progress()
        {
            return None;
        }
        let end = end.clone();
        record.end_ahead = Some(Box::new(EndAhead { end, ending }));
        Some(save(&self.store, record))
    }

    /// Resolves once every change queued so far, to any job, is on disk or
    /// failed to get there.
    pub(in crate::app::daemon_host) fn flush(&self) -> impl Future<Output = ()> + Send + 'static {
        self.store.flush()
    }
}

#[cfg(test)]
#[path = "registry_saving_tests.rs"]
mod tests;
