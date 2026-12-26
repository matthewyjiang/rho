//! The jobs of a session that was deleted, or whose files are not there.
//!
//! A session's record holds more than clients are shown: the limit an agent
//! started the session under, which one with no record opens without, and the
//! worktree cleanup removes as the session's own. So the record outlives
//! what clients see of it: while the files are away, for the session they
//! may bring back, and after a delete, for as long as the worktree is there.

use std::{future::Future, io, sync::Arc};

use rho_sdk::SessionId;
use serde::{Deserialize, Serialize};

use super::{persist, retention, save, JobRegistry, Saved, WaitingOnSurfaces};
use crate::{
    app::daemon_host::jobs::{JobId, JobRecord, JobState, JobSubject, Keeping, TurnEnd},
    worktree::{present, Aside},
};

/// Whether the session of a session job is there ([`JobRecord::presence`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::app::daemon_host) enum Presence {
    /// It is, and clients are shown the job.
    #[default]
    There,
    /// The daemon found nothing saved under it: its files are away and may
    /// come back, or it was deleted without the daemon, which then forgets it
    /// as it clears it.
    Away,
    /// It was deleted through the daemon, and its worktree or its job's file
    /// is still on disk.
    Deleted,
}

impl Presence {
    pub(in crate::app::daemon_host) fn is_there(&self) -> bool {
        *self == Self::There
    }
}

impl JobRegistry {
    /// The jobs clients are shown, oldest first: all but those that go with
    /// a session that is not there ([`retention::of_absent`]).
    pub(in crate::app::daemon_host) fn listed(&self) -> Vec<JobRecord> {
        let absent = retention::of_absent(&self.lock());
        let mut records = self.list();
        records
            .retain(|record| record.keeping != Keeping::Removing && !absent.contains(&record.id));
        records
    }

    /// Forgets the jobs [`retention::of_session`] says go with `session`,
    /// which was deleted or never saved. Its own, while its worktree is on
    /// disk, is kept as [`Presence::Deleted`] until
    /// [`Self::forget_without_worktree`], without the session's text. So is
    /// one whose file can't be removed. Call under the session's reopen
    /// lock, as a check of its worktree sets that aside for a while. The jobs
    /// are hidden once this returns, and gone from the disk once the future
    /// resolves: await it before answering a delete. Call on the runtime.
    ///
    /// # Errors
    ///
    /// When a file on disk may still hold text; call it again then.
    pub(in crate::app::daemon_host) fn forget_session(
        self: &Arc<Self>,
        session: &SessionId,
    ) -> impl Future<Output = io::Result<()>> + Send + 'static {
        let mut saves = Vec::new();
        let mut removals = Vec::new();
        {
            // Queued under the lock every write is queued under, so no write
            // of a job lands after this and brings its text back.
            let mut jobs = self.lock();
            for id in retention::of_session(&jobs, session) {
                let Some(record) = jobs.get_mut(&id) else {
                    continue;
                };
                record.presence = Presence::Deleted;
                clear_text(record);
                if has_worktree(record) {
                    saves.push(save(&self.store, record));
                } else if matches!(record.keeping, Keeping::MemoryOnly | Keeping::OnceUsed) {
                    // It has no file.
                    jobs.remove(&id);
                } else {
                    record.keeping = Keeping::Removing;
                    let removal = self.store.try_remove(&id);
                    removals.push((id, removal));
                }
            }
            self.changed.notify_waiters();
        }
        self.end_forgetting(saves, removals)
    }

    /// Sees `saves` and `removals` to their end, in a task: a caller that
    /// goes away must not leave a job half removed.
    fn end_forgetting(
        self: &Arc<Self>,
        saves: Vec<Saved>,
        removals: Vec<(JobId, Saved)>,
    ) -> impl Future<Output = io::Result<()>> + Send + 'static {
        let registry = Arc::clone(self);
        let ending = tokio::spawn(async move {
            let mut forgotten = Ok(());
            for saved in saves {
                forgotten = forgotten.and(saved.result().await);
            }
            for (id, removal) in removals {
                let ended = registry.end_removal(&id, removal).await;
                forgotten = forgotten.and(ended);
            }
            forgotten
        });
        async move {
            ending
                .await
                .unwrap_or_else(|error| Err(io::Error::other(error)))
        }
    }

    /// Drops job `id` once `removal` took its file. One whose file stays is
    /// kept, and saved without its text.
    async fn end_removal(&self, id: &JobId, mut removal: Saved) -> io::Result<()> {
        loop {
            let ended = removal.result().await;
            let saved = {
                let mut jobs = self.lock();
                let record = jobs.get_mut(id);
                let Some(record) = record.filter(|job| job.presence == Presence::Deleted) else {
                    // Forgotten by another delete, or opened again.
                    return Ok(());
                };
                if record.keeping != Keeping::Removing {
                    return ended;
                }
                // Another delete queued it again, and that one counts.
                match self.store.on_its_way(id) {
                    Some(newer) => {
                        removal = newer;
                        continue;
                    }
                    None if ended.is_ok() => {
                        jobs.remove(id);
                        self.changed.notify_waiters();
                        return Ok(());
                    }
                    None => {
                        record.keeping = Keeping::Stored;
                        save(&self.store, record)
                    }
                }
            };
            return saved.result().await;
        }
    }

    /// Drops the text of the jobs that go with `session`, under which nothing
    /// is saved. Call under the session's reopen lock.
    ///
    /// # Errors
    ///
    /// When a file on disk may still hold text.
    pub(in crate::app::daemon_host) fn clear_text_of(
        self: &Arc<Self>,
        session: &SessionId,
    ) -> impl Future<Output = io::Result<()>> + Send + 'static {
        let mut saves = Vec::new();
        let mut removals = Vec::new();
        let mut jobs = self.lock();
        for id in retention::of_session(&jobs, session) {
            if let Some(record) = jobs.get_mut(&id) {
                clear_text(record);
                if record.keeping == Keeping::Removing {
                    // Its removal may have failed unnoticed yet.
                    let removal = self.store.try_remove(&id);
                    removals.push((id, removal));
                } else {
                    saves.push(save(&self.store, record));
                }
            }
        }
        self.changed.notify_waiters();
        drop(jobs);
        self.end_forgetting(saves, removals)
    }

    /// Forgets job `id` if its session was deleted and its worktree is gone.
    /// Call as [`Self::forget_session`], or before any session can open. The
    /// job is gone from the disk once the future resolves: await it before
    /// answering that the session or its worktree is gone.
    pub(in crate::app::daemon_host) fn forget_without_worktree(
        &self,
        id: &JobId,
    ) -> impl Future<Output = ()> + Send + 'static {
        let mut jobs = self.lock();
        let deleted = |job: &JobRecord| {
            job.presence == Presence::Deleted
                // Its delete drops it, or keeps it should its file stay.
                && job.keeping != Keeping::Removing
                && !has_worktree(job)
        };
        if jobs.get(id).is_some_and(deleted) {
            self.forget(&mut jobs, id);
        }
        drop(jobs);
        self.saved(id)
    }

    /// Nothing is saved under `session`.
    pub(in crate::app::daemon_host) fn files_away(&self, session: &SessionId) {
        self.set_presence(session, |was| was == Presence::There, Presence::Away);
    }

    /// The files of `session`, which were away, are back.
    pub(in crate::app::daemon_host) fn files_back(&self, session: &SessionId) {
        self.set_presence(session, |was| was == Presence::Away, Presence::There);
    }

    /// `session` opened again, so it is there, whatever its job says.
    pub(in crate::app::daemon_host) fn reopened(&self, session: &SessionId) {
        self.set_presence(session, |was| was != Presence::There, Presence::There);
    }

    /// Records `presence` on `session`'s own jobs, where `from` allows it.
    fn set_presence(
        &self,
        session: &SessionId,
        from: impl Fn(Presence) -> bool,
        presence: Presence,
    ) {
        let mut jobs = self.lock();
        for record in jobs.values_mut() {
            let own =
                matches!(&record.subject, JobSubject::Session { session: own } if own == session);
            if own && from(record.presence) {
                record.presence = presence;
                if record.keeping == Keeping::Removing {
                    record.keeping = Keeping::Stored;
                }
                persist(&self.store, record);
                self.changed.notify_waiters();
            }
        }
    }
}

/// Drops what `record` holds of its session's text, and with it what its
/// session still owed others: nobody is told of a deleted session.
pub(super) fn clear_text(record: &mut JobRecord) {
    record.end_ahead = None;
    if let JobState::Ended(TurnEnd::Failed(reason)) = &mut record.state {
        reason.clear();
    }
    record.title = None;
    record.outcome = None;
    record.turn = None;
    record.word = None;
    record.reports.clear();
    record.questions.clear();
    record.waiting = WaitingOnSurfaces::default();
}

/// Whether the worktree the daemon added for `record`'s session is on disk,
/// or can't be told not to be, or waits for the next daemon to put it back. A
/// folder of several is while any is left.
fn has_worktree(record: &JobRecord) -> bool {
    record.worktree.as_ref().is_some_and(|own| {
        !matches!(present(&own.path), Ok(false)) || Aside::waiting_for(&own.path).is_some()
    })
}

#[cfg(test)]
#[path = "registry_gone_tests.rs"]
mod tests;
