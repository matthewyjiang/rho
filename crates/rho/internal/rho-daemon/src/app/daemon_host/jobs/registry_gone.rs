//! The jobs of a session that was deleted, or whose files are not there.
//!
//! A session's record holds more than clients are shown: the limit an agent
//! started the session under, which one with no record opens without, and the
//! worktree cleanup removes as the session's own. So the record outlives
//! what clients see of it: while the files are away, for the session they
//! may bring back, and after a delete, for as long as the worktree is there.

use rho_sdk::SessionId;
use serde::{Deserialize, Serialize};

use super::{persist, retention, JobRegistry, WaitingOnSurfaces};
use crate::app::daemon_host::jobs::{JobId, JobRecord, JobState, JobSubject, TurnEnd};
use rho_sessions::worktree::{present, Aside};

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

    /// Forgets the jobs [`retention::of_session`] says go with each of
    /// `sessions`, which was deleted or never saved, with one wait for the
    /// disk. Its own, while its worktree is on
    /// disk, is kept as [`Presence::Deleted`] until
    /// [`Self::forget_without_worktree`], without the session's text. So is
    /// one whose file can't be removed. Call under the session's reopen
    /// lock, as a check of its worktree sets that aside for a while.
    ///
    /// # Errors
    ///
    /// When a file on disk may still hold text; call it again then.
    pub(in crate::app::daemon_host) fn forget_sessions(
        &self,
        sessions: &[&SessionId],
    ) -> std::io::Result<()> {
        let mut kept = Vec::new();
        let mut removed = Vec::new();
        let mut jobs = self.lock();
        let of = |session: &&SessionId| retention::of_session(&jobs, session);
        let gone: Vec<_> = sessions.iter().flat_map(of).collect();
        for id in gone {
            let Some(mut record) = jobs.remove(&id) else {
                continue;
            };
            // Work of it that was cut off no longer holds back who started it.
            if let Some(parent) = &record.parent {
                self.work_moved(parent);
            }
            record.presence = Presence::Deleted;
            clear_text(&mut record);
            if has_worktree(&record) {
                persist(&self.store, &mut record);
                jobs.insert(id.clone(), record);
                kept.push(id);
            } else {
                self.store.tell(&record);
                // Out of `jobs`, so no change writes its record back.
                self.store.remove(&id);
                removed.push(record);
            }
        }
        drop(jobs);
        self.changed.notify_waiters();
        for mut record in removed {
            if self.store.saved(&record.id).is_err() {
                persist(&self.store, &mut record);
                kept.push(record.id.clone());
                self.lock().insert(record.id.clone(), record);
            }
        }
        self.all_of_saved(&kept)
    }

    fn all_of_saved(&self, jobs: &[JobId]) -> std::io::Result<()> {
        let saved = jobs.iter().map(|id| self.store.saved(id));
        saved.fold(Ok(()), Result::and)
    }

    /// Drops the text of the jobs that go with `session`, under which nothing
    /// is saved. Call under the session's reopen lock.
    ///
    /// # Errors
    ///
    /// When a file on disk may still hold text.
    pub(in crate::app::daemon_host) fn clear_text_of(
        &self,
        session: &SessionId,
    ) -> std::io::Result<()> {
        let mut jobs = self.lock();
        let ids = retention::of_session(&jobs, session);
        for id in &ids {
            if let Some(record) = jobs.get_mut(id) {
                clear_text(record);
                persist(&self.store, record);
            }
        }
        drop(jobs);
        self.changed.notify_waiters();
        self.all_of_saved(&ids)
    }

    /// Forgets job `id` if its session was deleted and its worktree is gone.
    /// Call as [`Self::forget_sessions`], or before any session can open.
    pub(in crate::app::daemon_host) fn forget_without_worktree(&self, id: &JobId) {
        let mut jobs = self.lock();
        let deleted = |job: &JobRecord| job.presence == Presence::Deleted && !has_worktree(job);
        if jobs.get(id).is_some_and(deleted) {
            self.forget(&mut jobs, id);
            drop(jobs);
            self.wait_saved(id);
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

/// Drops what `record` holds of its session's text, and with it what its
/// session still owed others: nobody is told of a deleted session.
fn clear_text(record: &mut JobRecord) {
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
