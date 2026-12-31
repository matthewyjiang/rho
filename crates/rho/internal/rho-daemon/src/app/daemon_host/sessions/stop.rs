//! The daemon's stop, or its restart in place (#1713), as its sessions see
//! it: no session opens, no turn starts, and every attached client is
//! detached, told why; then every turn stops and saves, and every job still
//! under way is recorded interrupted.

use std::{sync::Arc, time::Duration};

use rho_protocol::{DetachReason, RpcError};
use tokio::time::Instant;

use super::{errors::stopping, LoadedSession, Sessions};
use rho_daemon_link::daemon::Ending;

/// How long the daemon's stop waits for its turns to save once it was
/// asked to stop, before it records them interrupted and exits anyway. A
/// restart waits [`RESTART_DRAIN_TIMEOUT`] instead.
//
// Tripwire, not measured: a cancelled turn saves in milliseconds, so this
// fires only on a turn stuck in a tool that ignores the cancel. An ACP turn
// whose agent is sent a cleanup prompt after its cancel takes up to 3.4 s
// (`acp_runtime::v2::after_cancel::TAKEN_BUDGET` and its receipt). It runs from
// the stop request and stays under `DAEMON_STOP_TIMEOUT` (5 s) with room for
// the rest of the exit (44 ms max measured), so `rho daemon stop` still sees
// the daemon go.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(4);

/// How long a restart waits for its sessions to save and tear down once the
/// daemon stopped serving, before it exits instead of re-executing.
//
// Tripwire for a turn that is stuck, not slow: the MCP servers of many
// sessions take seconds to close on a busy host. The requests the daemon
// answers first take none of it. `DAEMON_RESTART_TIMEOUT` covers both, and
// docs/protocol.md states the two.
const RESTART_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a stop waits past its time for the background work its sessions
/// leave the next daemon, and as long again to hand it over.
//
// Tripwire for a disk that hangs: these writes wait for no flush. Twice this
// and `DRAIN_TIMEOUT` stay under `DAEMON_STOP_TIMEOUT`.
pub(super) const LAST_WRITES_TIMEOUT: Duration = Duration::from_millis(400);

/// How long a stop as `ending` waits, with the name of that limit.
pub(in crate::app::daemon_host) fn drain_timeout(ending: Ending) -> (&'static str, Duration) {
    match ending {
        Ending::Stop | Ending::Replace => ("DRAIN_TIMEOUT", DRAIN_TIMEOUT),
        Ending::Restart => ("RESTART_DRAIN_TIMEOUT", RESTART_DRAIN_TIMEOUT),
    }
}

impl Sessions {
    /// Starts the daemon's stop, or its restart: from now on no session
    /// opens, no turn starts, no client attaches, and every client attached
    /// to a session, even by an attach that raced the stop, is detached as
    /// `told`, `daemon_stopping` or `restarting`. Call before the transport
    /// closes the connections, so each client learns why. Calling again
    /// keeps what the first call told.
    pub(in crate::app::daemon_host) fn begin_stop(&self, told: DetachReason) {
        // Under the lock `add` checks `stopping` under, so no session is
        // added after this with its feed open.
        let loaded = self.loaded();
        let told = *self.stop_told.get_or_init(|| told);
        self.background_history.begin_stop();
        self.stopping.cancel();
        for session in loaded.values() {
            // A client that follows an unsaved session may open another in
            // its folder once a daemon answers again, as the TUI does after
            // a restart, so the folder stays. Under `loaded` still, so a
            // second stop, which finds the feeds closed, cannot drain the
            // sessions before this.
            if session.feed.followed() {
                self.made_folders.forget(&session.workspace);
            }
            session.background.workflows().cancel_drivers();
            session.feed.close(told);
        }
    }

    /// From `until` on, no one waits here for a flush of a job's or a pull
    /// request record, or of a queue.
    pub(in crate::app::daemon_host) fn limit_waits(&self, until: Instant) {
        self.jobs.limit_waits(until.into_std());
        let pull_requests = self.pull_requests.service();
        pull_requests.limit_waits(until.into_std());
        self.queues.limit_waits(until.into_std());
    }

    /// Waits until the disk has every job and pull request record.
    pub(in crate::app::daemon_host) fn save_records(&self) {
        self.jobs.all_saved();
        self.pull_requests.service().all_saved();
    }

    /// Stops every session for the daemon's exit as `ending`, beginning the
    /// stop if [`Self::begin_stop`] has not. Stops each turn, waits for the
    /// turns to save and the runtimes to tear down, the idle unload's
    /// included, until [`DRAIN_TIMEOUT`] after `stop_requested`, or for a
    /// restart until [`RESTART_DRAIN_TIMEOUT`] from now, and records every
    /// job still under way as interrupted. The sessions that saved nothing are
    /// forgotten, and the empty folders the daemon made for them go too. A
    /// restart or a replacement hands the background work it took to the next
    /// daemon, drained or not. The records wait for the disk until the same
    /// deadline, and are put in place without a flush after it. A restart or a
    /// replacement waits for that however long it takes, as the marks of what
    /// goes on after it are among them.
    /// Returns whether every turn saved and every runtime was torn down in
    /// time. Call once the daemon stopped serving.
    pub(in crate::app::daemon_host) async fn stop(
        &self,
        ending: Ending,
        stop_requested: Instant,
    ) -> bool {
        let (limit, timeout) = drain_timeout(ending);
        let from = match ending {
            Ending::Stop | Ending::Replace => stop_requested,
            Ending::Restart => Instant::now(),
        };
        let deadline = from + timeout;
        self.limit_waits(deadline);
        self.begin_stop(DetachReason::DaemonStopping);
        self.guest_revoke(None).await;
        let sessions: Vec<_> = self.loaded().drain().map(|(_, session)| session).collect();
        for session in &sessions {
            // The turn stops as one its client lost, so the session keeps
            // what a later daemon resumes (#1661).
            session.handle.close();
        }
        let teardowns = sessions.iter().map(|session| async move {
            // Free once the session's turn saved and recorded its end.
            let engine = session.engine.lock().await.take();
            if let Some(engine) = engine {
                let saved = engine.is_saved();
                let staged = if saved {
                    Ok(None)
                } else {
                    self.stage_discard(session).await
                };
                self.drain_uploads(session).await;
                let retired = match staged {
                    Ok(None) => true,
                    Ok(Some(mut retirement)) => matches!(
                        tokio::task::spawn_blocking(move || retirement.discard()).await,
                        Ok(Ok(()))
                    ),
                    Err(_) => false,
                };
                // What the teardown ends, a later daemon tells the agent;
                // recorded before it too, should it overrun the deadline.
                record_background(session).await;
                tokio::join!(session.background.workflows().shutdown(), engine.shutdown());
                record_background(session).await;
                return (retired, (!saved).then_some(session));
            }
            (true, None)
        });
        let mut tearing_down = Box::pin(futures_util::future::join_all(teardowns));
        let (teardowns, unloads, pending) = tokio::join!(
            tokio::time::timeout_at(deadline, &mut tearing_down),
            tokio::time::timeout_at(deadline, self.unloading.write()),
            tokio::time::timeout_at(deadline, self.finish_discards()),
        );
        let drained = teardowns.is_ok() && unloads.is_ok();
        match ending {
            // After the turns, whose ends decide which queues are held.
            Ending::Restart | Ending::Replace => self.queues.leave_running(),
            Ending::Stop => {}
        }
        if !drained {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::stop",
                ?timeout,
                "sessions did not save and close within {limit}; exiting anyway"
            );
            // A session cut off by the deadline may not have recorded its
            // latest work.
            let records = futures_util::future::join_all(sessions.iter().map(record_background));
            let _ = tokio::time::timeout(LAST_WRITES_TIMEOUT, records).await;
        }
        // On disk before the sessions cut off drop, which can take longer
        // than whoever waits for this process gives it.
        if matches!(ending, Ending::Restart | Ending::Replace)
            && tokio::time::timeout(LAST_WRITES_TIMEOUT, self.background_history.hand_off())
                .await
                .is_err()
        {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::stop",
                ?LAST_WRITES_TIMEOUT,
                "restart handoff did not finish in time"
            );
        }
        drop(tearing_down);
        let (retired, dropped): (Vec<_>, Vec<_>) =
            teardowns.unwrap_or_default().into_iter().unzip();
        if !matches!(pending, Ok(true)) || retired.contains(&false) {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::stop", "could not retire discarded session uploads at shutdown");
        }
        // Nothing on disk could reopen them.
        let dropped: Vec<_> = dropped.into_iter().flatten().collect();
        let unsaved: Vec<_> = dropped.iter().map(|session| &session.id).collect();
        self.forget_sessions(&unsaved);
        // Only once every session is torn down: one cut off by the deadline
        // may still work in a folder.
        if drained {
            let folders = dropped.iter().map(|session| session.workspace.clone());
            let removed = self.remove_dropped_folders(folders.collect());
            if tokio::time::timeout_at(deadline, removed).await.is_err() {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::stop", "could not remove the folders of unsaved sessions in time");
            }
        }
        // After the sessions, which close their contexts as they tear down.
        if let Some(browsers) = &self.browsers {
            browsers.close().await;
        }
        self.jobs.close();
        // Dropping a session writes too. This process holds the sessions' files
        // until then, so the next daemon waits for it while there is time.
        let freed = tokio::task::spawn_blocking(move || drop(sessions));
        let _ = tokio::time::timeout_at(deadline, freed).await;
        // Restart depends on runtime teardown, not upload storage availability.
        drained
    }

    /// `Ok` until the daemon starts stopping, then the refusal every new
    /// session, prompt, and attach gets.
    pub(super) fn refuse_when_stopping(&self) -> Result<(), RpcError> {
        if self.stopping.is_cancelled() {
            Err(stopping())
        } else {
            Ok(())
        }
    }
}

/// Records `session`'s background work off the caller's task: a stop's
/// deadline runs in the task that tears the sessions down, so a write that
/// hangs there would hold up the deadline too.
async fn record_background(session: &Arc<LoadedSession>) {
    let session = Arc::clone(session);
    let _ = tokio::task::spawn_blocking(move || session.background.record()).await;
}

#[cfg(test)]
#[path = "stop_tests.rs"]
mod tests;
