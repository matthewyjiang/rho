//! What the daemon keeps of a session goes with the session.
//!
//! [`Sessions::forget_session`] is the one place that drops it, when the
//! daemon deletes the session, drops one that saved nothing, or clears one
//! that was deleted without it, as by `rho sessions rm` (see [`super::clear`]).
//! One whose files are away for a while must keep its job, whose limit it
//! opens under should they come back. So the check that finds nothing saved
//! under a session ([`Sessions::forget_deleted_sessions`]) drops only what is
//! watched for it and hides its job.

use std::collections::{HashMap, HashSet};

use rho_sdk::SessionId;

use super::{store::store_blocking, t3_wake::WakeSignal, Sessions};
use crate::app::daemon_host::{
    jobs::{JobSubject, Presence},
    wire::session_to_wire,
};
use rho_pull_requests::WATCH_POLL;
use rho_sessions::session::Session as StoredSession;

impl Sessions {
    /// Drops everything the daemon keeps of session `id`, which is gone:
    /// its job and the ended subagent runs under it, which tells the clients
    /// that follow the jobs, and what [`Self::forget_watched`] does.
    pub(super) fn forget_session(&self, id: &SessionId) {
        self.forget_sessions(&[id]);
    }

    /// [`Self::forget_session`] for each of `ids`, with one wait for the disk.
    pub(super) fn forget_sessions(&self, ids: &[&SessionId]) {
        if let Err(error) = self.try_forget_sessions(ids) {
            tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::forget", sessions = ?ids, %error, "could not clear what the daemon kept of a deleted session");
        }
    }

    /// [`Self::forget_session`], for a caller that tries again when the
    /// job's or the queue's file could not be cleared.
    pub(super) fn try_forget_session(&self, id: &SessionId) -> std::io::Result<()> {
        self.try_forget_sessions(&[id])
    }

    fn try_forget_sessions(&self, ids: &[&SessionId]) -> std::io::Result<()> {
        super::marks::lists_changed();
        let watched = ids.iter().map(|id| self.forget_watched(id));
        let watched = watched.fold(Ok(()), Result::and);
        // Not in `forget_watched`: a session whose files are only away keeps
        // its commands.
        #[cfg(unix)]
        self.end_unbound_processes(ids);
        self.jobs.forget_sessions(ids).and(watched)
    }

    /// Drops session `id`'s pull requests, triggers, queued messages and
    /// ended background work, and a T3 wake watcher's recorded wait.
    /// Fails when the queue's file could not be deleted.
    fn forget_watched(&self, id: &SessionId) -> std::io::Result<()> {
        WakeSignal::forget(&self.wakes, id.as_str());
        self.pull_requests.forget(id);
        self.triggers.forget(&session_to_wire(id.clone()));
        self.background_history.forget(id);
        self.queues.forget(id)
    }

    /// Checks for sessions deleted without the daemon at once, which at the
    /// daemon's start is before the pull request loop's first period ends,
    /// and then every [`WATCH_POLL`], so a deleted session's watches are
    /// read about once more at most, and whenever a delete failed or
    /// found nothing saved, until the daemon starts stopping.
    pub(in crate::app::daemon_host) async fn forget_deleted_sessions(&self) {
        loop {
            self.forget_deleted().await;
            self.to_clear.notify_one();
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = tokio::time::sleep(WATCH_POLL) => {}
                () = self.deleted_elsewhere.notified() => {}
            }
        }
    }

    /// Hides the job of each session the daemon has not loaded and nothing is
    /// saved under, and drops what is watched for it: one another process
    /// deleted, which it can only while the daemon has it unloaded; a session
    /// deleted with its parent; or one whose files are away. Otherwise
    /// clients would list its last turn, and its watches would be read and
    /// its news try to wake it, for good. Shows the job of one whose files
    /// are back.
    ///
    /// A loaded session is kept though it saved nothing yet, as a new one
    /// a client linked a pull request to before its first prompt.
    pub(super) async fn forget_deleted(&self) {
        let mut watched: HashSet<SessionId> = self
            .pull_requests
            .service()
            .sessions()
            .into_iter()
            .collect();
        watched.extend(self.sessions_of_triggers());
        watched.extend(self.queues.sessions());
        let jobs = self.jobs.list().into_iter();
        let presence: HashMap<SessionId, Presence> = jobs
            .filter_map(|job| match job.subject {
                JobSubject::Session { session } => Some((session, job.presence)),
                // A run goes with the session it ran under, or once retention
                // forgets it.
                JobSubject::Subagent { .. } | JobSubject::Workflow { .. } => None,
            })
            .collect();
        let mut unloaded: HashSet<SessionId> = watched.iter().cloned().collect();
        unloaded.extend(presence.keys().cloned());
        {
            // After the jobs: a session's job is registered under this lock.
            let loaded = self.loaded();
            unloaded.retain(|id| !loaded.contains_key(id));
        }
        if unloaded.is_empty() {
            return;
        }
        let rho_home = self.rho_home.clone();
        let saved = store_blocking("look for deleted sessions", move || {
            StoredSession::ids_on_disk(&rho_home)
        })
        .await;
        let saved = match saved {
            Ok(saved) => saved,
            // Kept until a later check can tell.
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::forget", error = %error.message, "could not check for deleted sessions");
                return;
            }
        };
        for id in &unloaded {
            let is_saved = saved.contains(id.as_str());
            let known = presence.get(id);
            let is_new = match is_saved {
                true => known == Some(&Presence::Away),
                false => watched.contains(id) || known.is_some_and(Presence::is_there),
            };
            if !is_new {
                continue;
            }
            // An unload discarding it reads its job until it is done, and
            // so does what cleans up or restores its worktree.
            let Some(_reopening) = self.unless_stopping(self.reopening.lock(id)).await else {
                return;
            };
            // Reopened meanwhile.
            if self.loaded().contains_key(id) {
                continue;
            }
            if is_saved {
                self.jobs.files_back(id);
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::forget", session = %id, "found the files of a session again");
            } else {
                self.jobs.files_away(id);
                if let Err(error) = self.forget_watched(id) {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::forget", session = %id, %error, "could not delete a deleted session's queue");
                }
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::forget", session = %id, "nothing is saved under a session any more");
            }
        }
    }
}

#[cfg(test)]
#[path = "forget_tests.rs"]
mod tests;
