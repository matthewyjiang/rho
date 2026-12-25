//! Waking a session for a background task an earlier daemon's end took from
//! it (see `app::lost_work`), as the task's exit would have.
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
//!
//! Nor is one woken again after a daemon that woke it crashed, maybe for what
//! it did: a lost task may be what brings the daemon down, and its agent may
//! start it again (see `background_history`).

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
    /// Reads what the runs of session `id`'s lost subagents wrote, for the
    /// turn that tells of them.
    pub(super) async fn read_lost_runs(&self, id: &SessionId) {
        let (history, session) = (self.background_history.clone(), id.clone());
        if !history.lost(id).has_any() {
            return;
        }
        let read = store_blocking("read the runs of lost subagents", move || {
            history.read_lost_runs(&session);
            Ok(())
        });
        if let Err(error) = read.await {
            tracing::warn!(session = %id, %error, "could not read the runs of lost subagents");
        }
    }

    /// Lets the work the session was not told of wake it, unless the person
    /// is through with it. Call before its idle watcher starts.
    pub(super) async fn let_lost_wake(&self, session: &LoadedSession) {
        if let Some(lost) = session.background.lost_work() {
            // One without a watcher starts no turn for it.
            if lost.has_waking() && session.idle_wake.is_some() {
                let may_wake =
                    !self.is_through_with(&session.id).await && self.try_wake(&session.id).await;
                lost.set_may_wake(may_wake);
            }
        }
    }

    /// Wakes each closed session an earlier daemon's end took a task from,
    /// once clients had `reconnect` to open it themselves, until the daemon
    /// starts stopping.
    pub(in crate::app::daemon_host) async fn wake_for_lost_tasks(&self, reconnect: Duration) {
        let history = self.background_history.clone();
        let woken = store_blocking("look for sessions woken before a crash", move || {
            history.find_woken();
            Ok(())
        });
        if let Err(error) = woken.await {
            tracing::warn!(%error, "could not look for sessions woken before a crash");
        }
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
            || !self.background_history.lost(id).has_waking()
            || self.takes_no_daemon_turns(id)
            || self.is_through_with(id).await
        {
            return false;
        }
        // Before the opening, which may be what brings the daemon down.
        if !self.try_wake(id).await {
            tracing::info!(session = %id, "not waking a session for its lost task; it is told with its next turn");
            return false;
        }
        match self.session_unattended(id).await {
            Ok(_) => {
                tracing::info!(session = %id, "opened a session that lost a background task with an earlier daemon");
            }
            Err(error) => {
                self.background_history.wake_failed(id);
                tracing::warn!(
                    session = %id,
                    %error,
                    "could not open a session that lost a background task; it is told with its next turn"
                );
            }
        }
        true
    }

    /// Whether session `id` may be woken for its lost task, which is then
    /// noted (see `background_history`).
    async fn try_wake(&self, id: &SessionId) -> bool {
        let (history, session) = (self.background_history.clone(), id.clone());
        let noted = store_blocking("note a wake for a lost background task", move || {
            Ok(history.try_wake(&session))
        });
        noted.await.unwrap_or_else(|error| {
            tracing::warn!(session = %id, %error, "could not note a wake for a lost background task");
            false
        })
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
