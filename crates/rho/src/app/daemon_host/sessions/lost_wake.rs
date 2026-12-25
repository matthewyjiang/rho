//! Waking a session for a background task an earlier daemon's end took from
//! it (see `app::lost_processes`), as the task's exit would have.
//!
//! A session a client opens finds the lost task waiting as it loads, and its
//! idle watcher starts the turn that takes it (see `idle_wake`). A session
//! no client opens is opened here, the way pull request news opens one (see
//! `unattended`): once clients had time to come back, one session at a time
//! and [`START_GAP`] apart, as triggers are, since each opening calls a
//! model. Each is tried once: one that can't be opened, or whose turn fails,
//! is told with its next turn, whatever starts it. One that waits for a
//! person to say whether projects' hooks are trusted is tried again once
//! somebody did.
//!
//! A session the person is through with is not woken, only told with its next
//! turn: one whose last turn was cancelled, or that is marked done with
//! nothing since. A turn the daemon's end cut off is no cancelled one: it is
//! recorded as interrupted (see `turn`).

use std::time::Duration;

use rho_sdk::SessionId;

use super::{super::jobs::SessionJob, store::store_blocking, LoadedSession, Sessions};
use crate::{
    app::{
        daemon_host::jobs::{JobState, TurnEnd},
        triggers::START_GAP,
    },
    session::Session as StoredSession,
};

impl Sessions {
    /// Lets the processes an earlier daemon took from `session` wake it,
    /// unless the person is through with it. Call before its idle watcher
    /// starts.
    pub(super) async fn let_lost_wake(&self, session: &LoadedSession) {
        if let Some(lost) = session.background.lost_processes() {
            if lost.has_task() {
                lost.set_may_wake(!self.is_through_with(&session.id).await);
            }
        }
    }

    /// Wakes each closed session an earlier daemon's end took a task from,
    /// once clients had `reconnect` to open it themselves, until the daemon
    /// starts stopping.
    pub(in crate::app::daemon_host) async fn wake_for_lost_tasks(&self, reconnect: Duration) {
        if self
            .unless_stopping(tokio::time::sleep(reconnect))
            .await
            .is_none()
        {
            return;
        }
        let history = self.background_history.clone();
        let found = store_blocking("look for lost background tasks", move || {
            Ok(history.sessions_with_lost_tasks())
        });
        let mut sessions = found.await.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not look for lost background tasks");
            Vec::new()
        });
        while !sessions.is_empty() {
            let mut waiting = Vec::new();
            for id in std::mem::take(&mut sessions) {
                if self.still_waits_for_hooks_setting(&id).await {
                    waiting.push(id);
                    continue;
                }
                if !self.open_for_lost_task(&id).await {
                    continue;
                }
                let gap = tokio::time::sleep(Duration::from_secs(START_GAP));
                if self.unless_stopping(gap).await.is_none() {
                    return;
                }
            }
            sessions = waiting;
            if sessions.is_empty() {
                return;
            }
            tracing::info!(
                sessions = sessions.len(),
                "sessions that lost a background task wait until \"Trust projects' hooks\" is set"
            );
            let set = self.hooks_trust_set.notified();
            if self.unless_stopping(set).await.is_none() {
                return;
            }
        }
    }

    /// Opens session `id`, whose idle watcher then starts the turn that
    /// tells it. Whether it tried.
    async fn open_for_lost_task(&self, id: &SessionId) -> bool {
        // One a client opened meanwhile hears of it itself.
        if self.loaded().contains_key(id)
            || !self.background_history.lost(id).has_task()
            || self.takes_no_daemon_turns(id)
            || self.is_through_with(id).await
        {
            return false;
        }
        match self.session_unattended(id).await {
            Ok(_) => {
                tracing::info!(session = %id, "opened a session that lost a background task with an earlier daemon");
            }
            Err(error) => {
                tracing::warn!(
                    session = %id,
                    %error,
                    "could not open a session that lost a background task; it is told with its next turn"
                );
            }
        }
        true
    }

    /// Whether the person is through with session `id` for now: they
    /// cancelled its last turn, or it is marked done with nothing since.
    async fn is_through_with(&self, id: &SessionId) -> bool {
        let SessionJob::Last(job) = self.jobs.session_job(id) else {
            return false;
        };
        if job.state == JobState::Ended(TurnEnd::Cancelled) {
            return true;
        }
        let (rho_home, session) = (self.rho_home.clone(), id.clone());
        let read = store_blocking("read the session's mark", move || {
            StoredSession::is_done(&rho_home, session.as_str(), job.updated_at)
        });
        read.await.unwrap_or_else(|error| {
            tracing::warn!(session = %id, %error, "could not read a session's mark; waking it for its lost task");
            false
        })
    }
}

#[cfg(test)]
#[path = "lost_wake_tests.rs"]
mod tests;
