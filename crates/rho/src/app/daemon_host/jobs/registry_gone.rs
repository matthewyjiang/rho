//! The jobs of a session that was deleted, or whose files are not there.
//!
//! A session's record holds more than clients are shown: the limit an agent
//! started the session under, which one with no record opens without, and the
//! worktree cleanup removes as the session's own. So the record outlives
//! what clients see of it: while the files are away, for the session they
//! may bring back, and after a delete, for as long as the worktree is there.

use std::future::Future;

use rho_sdk::SessionId;
use serde::{Deserialize, Serialize};

use super::{persist, retention, JobRegistry, WaitingOnSurfaces};
use crate::{
    app::daemon_host::jobs::{JobId, JobRecord, JobSubject},
    worktree::{present, Aside},
};

/// Whether the session of a session job is there ([`JobRecord::presence`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::app::daemon_host) enum Presence {
    /// It is, and clients are shown the job.
    #[default]
    There,
    /// The daemon found nothing saved under it: it was deleted without the
    /// daemon, or its files are away and may come back.
    Away,
    /// It was deleted through the daemon, and its worktree is still on disk.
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
        records.retain(|record| !absent.contains(&record.id));
        records
    }

    /// Forgets the jobs [`retention::of_session`] says go with `session`,
    /// which was deleted or never saved. Its own, while its worktree is on
    /// disk, is kept as [`Presence::Deleted`] until
    /// [`Self::forget_without_worktree`]. Call under the session's reopen
    /// lock, as a check of its worktree sets that aside for a while. The jobs
    /// are gone from memory once this returns, and from the disk once the
    /// future resolves: await it before answering a delete.
    pub(in crate::app::daemon_host) fn forget_session(
        &self,
        session: &SessionId,
    ) -> impl Future<Output = ()> + Send + 'static {
        // Queued under the lock every write is queued under, so a removal is
        // the last change of the job's file.
        let mut jobs = self.lock();
        let gone = retention::of_session(&jobs, session);
        for id in &gone {
            match jobs.get_mut(id) {
                Some(record) if has_worktree(record) => {
                    record.presence = Presence::Deleted;
                    // Nothing of it is to be pushed any more.
                    record.waiting = WaitingOnSurfaces::default();
                    persist(&self.store, record);
                }
                Some(_) | None => self.forget(&mut jobs, id),
            }
        }
        self.changed.notify_waiters();
        self.all_saved(&gone)
    }

    /// Forgets job `id` if its session was deleted and its worktree is gone.
    /// Call as [`Self::forget_session`], or before any session can open.
    pub(in crate::app::daemon_host) fn forget_without_worktree(&self, id: &JobId) {
        let mut jobs = self.lock();
        let deleted = |job: &JobRecord| job.presence == Presence::Deleted && !has_worktree(job);
        if jobs.get(id).is_some_and(deleted) {
            self.forget(&mut jobs, id);
        }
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
                persist(&self.store, record);
                self.changed.notify_waiters();
            }
        }
    }
}

/// Whether the worktree the daemon added for `record`'s session is on disk,
/// or can't be told not to be, or waits for the next daemon to put it back. A
/// folder of several is while any is left.
fn has_worktree(record: &JobRecord) -> bool {
    record.worktree.as_ref().is_some_and(|own| {
        !matches!(present(&own.path), Ok(false)) || Aside::waiting_for(&own.path).is_some()
    })
}
