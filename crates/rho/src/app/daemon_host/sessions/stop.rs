//! The daemon's stop, or its restart in place (#1713), as its sessions see
//! it: no session opens, no turn starts, and every attached client is
//! detached, told why; then every turn stops and saves, and every job still
//! under way is recorded interrupted.

use std::time::Duration;

use rho_protocol::{DetachReason, RpcError};

use super::{dropped_folder::Dropped, errors::stopping, Sessions};

/// How long the daemon's stop waits for its turns to save once it was
/// asked to stop, before it records them interrupted and exits anyway.
//
// Tripwire, not measured: a cancelled turn saves in milliseconds, so this
// fires only on a turn stuck in a tool that ignores the cancel. An ACP turn
// whose agent is sent a cleanup prompt after its cancel takes up to 3.4 s
// (`acp_runtime::v2::after_cancel::TAKEN_BUDGET` and its receipt). It runs from
// the stop request and stays under `DAEMON_STOP_TIMEOUT` (5 s) with room for
// the rest of the exit (44 ms max measured), so `rho daemon stop` still sees
// the daemon go. `rho daemon restart` drains the same way; an upgrade waits
// for the daemon to be idle first, so it has nothing to drain.
// docs/protocol.md states it, beside `DAEMON_RESTART_TIMEOUT`.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(4);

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
        self.stopping.cancel();
        let mut followed = Vec::new();
        for session in loaded.values() {
            if session.feed.followed() {
                followed.push(session.workspace.clone());
            }
            session.feed.close(told);
        }
        // Forgetting may wait on a removal's file work, which must not hold
        // up every request that takes this lock.
        drop(loaded);
        // A client that follows an unsaved session may open another in its
        // folder once a daemon answers again, as the TUI does after a
        // restart, so the folder stays.
        for folder in followed {
            self.made_folders.forget(&folder);
        }
    }

    /// Stops every session for the daemon's exit, beginning the stop if
    /// [`Self::begin_stop`] has not. Stops each turn, waits until
    /// [`DRAIN_TIMEOUT`] after `stop_requested` for the turns to save and
    /// the runtimes to tear down, the idle unload's included, and records
    /// every job still under way as interrupted. The empty folders the daemon
    /// made for sessions that saved nothing go too. Returns whether every turn
    /// saved and every runtime was torn down in time.
    pub(in crate::app::daemon_host) async fn stop(
        &self,
        stop_requested: tokio::time::Instant,
    ) -> bool {
        self.begin_stop(DetachReason::DaemonStopping);
        self.guest_revoke(None).await;
        let sessions: Vec<_> = self.loaded().drain().map(|(_, session)| session).collect();
        for session in &sessions {
            // The turn stops as one its client lost, so the session keeps
            // what a later daemon resumes (#1661).
            session.handle.close();
        }
        let teardowns = sessions.iter().map(|session| async {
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
                engine.shutdown().await;
                return (retired, (!saved).then(|| Dropped::of(session)));
            }
            (true, None)
        });
        let deadline = stop_requested + DRAIN_TIMEOUT;
        let (teardowns, unloads, pending) = tokio::join!(
            tokio::time::timeout_at(deadline, futures_util::future::join_all(teardowns)),
            tokio::time::timeout_at(deadline, self.unloading.write()),
            tokio::time::timeout_at(deadline, self.finish_discards()),
        );
        let drained = teardowns.is_ok() && unloads.is_ok();
        if !drained {
            tracing::warn!(
                timeout = ?DRAIN_TIMEOUT,
                "turns did not save within DRAIN_TIMEOUT of the stop request; exiting anyway"
            );
        }
        let (retired, dropped): (Vec<_>, Vec<_>) =
            teardowns.unwrap_or_default().into_iter().unzip();
        if !matches!(pending, Ok(true)) || retired.contains(&false) {
            tracing::warn!("could not retire discarded session uploads at shutdown");
        }
        // Only once every session is torn down: one cut off by the deadline
        // may still work in a folder.
        if drained {
            let removed = self.remove_dropped_folders(dropped.into_iter().flatten().collect());
            if tokio::time::timeout_at(deadline, removed).await.is_err() {
                tracing::warn!("could not remove the folders of unsaved sessions in time");
            }
        }
        // After the sessions, which close their contexts as they tear down.
        if let Some(browsers) = &self.browsers {
            browsers.close().await;
        }
        self.jobs.close();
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
