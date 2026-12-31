//! Waking a session for a background task an earlier daemon's end took from
//! it (see `app::lost_work`), or for the turns it started that a restart
//! interrupted (see `peer_wake`).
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
//! turn: one whose last turn was cancelled, or that is done with nothing
//! since, as they marked it or it reported. One done only because its pull
//! requests merged is woken, and so is one that answered a turn since its
//! report and told nothing: the task may have been the work left. A turn the
//! daemon's end cut off is no cancelled one: it is recorded as interrupted
//! (see `turn`).
//!
//! The same goes for a command that outlived the daemon and ended since (see
//! `process_recovery`).
//!
//! Without a clean handoff the work waits for the session's next turn, as
//! does what a turn ended without taking.

use std::time::Duration;

use rho_sdk::SessionId;

use super::{
    super::jobs::SessionJob, store::store_blocking, unattended::OpenedFor, LoadedSession, Sessions,
};
use crate::app::daemon_host::jobs::{JobState, TurnEnd};
use rho_sessions::{
    app::triggers::START_GAP,
    session::{Session as StoredSession, SessionMark},
};

impl Sessions {
    /// Reads what the runs of session `id`'s lost subagents wrote, for the
    /// turn that tells of them.
    pub(super) async fn read_lost_runs(&self, id: &SessionId) {
        let (history, session) = (self.background_history.clone(), id.clone());
        if history.lost(id).subagents().is_empty() {
            return;
        }
        let read = store_blocking("read the runs of lost subagents", move || {
            history.read_lost_runs(&session);
            Ok(())
        });
        if let Err(error) = read.await {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::lost_wake", session = %id, %error, "could not read the runs of lost subagents");
        }
    }

    /// Holds the work the session was not told of for its next turn if the
    /// person is through with it. Call before its idle watcher starts.
    pub(super) async fn hold_lost_if_through(&self, session: &LoadedSession) {
        // One without a watcher starts no turn for it.
        if session.idle_wake.is_none() {
            return;
        }
        let lost = session.background.lost_work();
        let lost = lost.filter(|lost| lost.has_waking());
        // While a command runs, a hold would have the idle unload end it.
        let ended = session
            .background
            .processes()
            .is_some_and(|processes| processes.has_task_result() && !processes.has_live_task());
        if (lost.is_none() && !ended) || !self.rests(&session.id).await {
            return;
        }
        if let Some(lost) = lost {
            lost.set_held(true);
        }
        if ended {
            session.hold_wake_under(&session.turn());
            session.mark_wake_given_up();
        }
    }

    /// Whether nothing an earlier daemon left session `id` is to wake it: the
    /// person is through with it, or its results were held for its next turn.
    pub(super) async fn rests(&self, id: &SessionId) -> bool {
        self.background_history.holds(id) || self.is_through_with(id).await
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
        let starters = self.restart_resumes.take_starters();
        let mut sessions = self.background_history.sessions_with_lost_tasks();
        sessions.retain(|id| !starters.contains_key(id));
        sessions.extend(starters.keys().cloned());
        while !sessions.is_empty() {
            let mut waiting = Vec::new();
            for id in std::mem::take(&mut sessions) {
                if self
                    .still_waits_for_hooks_setting(&id, OpenedFor::DaemonTurn)
                    .await
                {
                    waiting.push(id);
                    continue;
                }
                let owed = starters.get(&id).is_some_and(|jobs| {
                    let starter = rho_sessions::app::session_address::Addressed::Here(id.clone());
                    jobs.iter().any(|job| {
                        self.jobs.untold_end(job, &starter).is_some_and(|end| {
                            end.end == TurnEnd::Interrupted && !self.goes_on(&end.session)
                        })
                    })
                });
                if !self.background_history.lost_in_restart(&id) && (!owed || self.goes_on(&id)) {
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
            tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::lost_wake",
                sessions = sessions.len(),
                "sessions with restart notices wait until \"Trust projects' hooks\" is set"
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
            || self.takes_no_daemon_turns(id)
            || self.is_through_with(id).await
        {
            return false;
        }
        match self.session_unattended(id, OpenedFor::DaemonTurn).await {
            Ok(_) => {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::lost_wake", session = %id, "opened a session with restart notices");
            }
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::lost_wake",
                    session = %id,
                    %error,
                    "could not open a session with restart notices; it is told with its next turn"
                );
            }
        }
        true
    }

    /// Whether the person is through with session `id` for now: they
    /// cancelled its last turn, or it is done with nothing since, as they
    /// marked it or it reported.
    async fn is_through_with(&self, id: &SessionId) -> bool {
        let SessionJob::Last(job) = self.jobs.session_job(id) else {
            return false;
        };
        if job.state == JobState::Ended(TurnEnd::Cancelled) {
            return true;
        }
        let links = self.pull_requests.service().standing(id);
        let [listing] = &self.jobs.listing_of([id.as_str()])[..] else {
            return false;
        };
        let reported = listing.work.reported_done_at(links);
        let (rho_home, session) = (self.rho_home.clone(), id.clone());
        let read = store_blocking("read the session's mark", move || {
            let shown = StoredSession::shown_mark(&rho_home, session.as_str(), reported)?;
            Ok(match reported {
                Some(_) => matches!(shown, Some(SessionMark::Done { .. })),
                None => StoredSession::is_done(&rho_home, session.as_str(), job.updated_at)?,
            })
        });
        read.await.unwrap_or_else(|error| {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::lost_wake", session = %id, %error, "could not read a session's mark; waking it for its lost task");
            false
        })
    }
}

#[cfg(test)]
#[path = "lost_wake_tests.rs"]
mod tests;
