//! Running queues on in a daemon that was restarted or updated, with no
//! client connected.

use std::time::Duration;

use rho_protocol::{ErrorCode, RpcError};

use crate::app::daemon_host::sessions::{unattended::OpenedFor, Sessions};

/// How long to wait after each try to open a session whose queue waits, `None`
/// after the last: over three minutes in all, which outlasts most stalls of a
/// disk.
pub(super) fn pauses() -> impl Iterator<Item = Option<Duration>> {
    let pauses = [1, 3, 10, 30, 60, 90].map(|seconds| Some(Duration::from_secs(seconds)));
    pauses.into_iter().chain([None])
}

/// Whether a session that did not open for `error` may open later with
/// nobody's help: a job writes it, or a read of the store failed.
pub(super) fn may_pass(error: &RpcError) -> bool {
    matches!(
        error.error_code(),
        Some(ErrorCode::SessionBusy | ErrorCode::InternalError)
    )
}

impl Sessions {
    /// Opens each session whose queue the last daemon left to run on, once
    /// clients had `reconnect` to come back: one that does opens its session
    /// in the environment its person has, which this cannot. One at a time,
    /// as opening starts processes, and those that may open later again
    /// after each of [`pauses`].
    pub(in crate::app::daemon_host) async fn run_saved_queues(&self, reconnect: Duration) {
        if !self.pause(reconnect).await {
            return;
        }
        let mut waiting = self.queues.running_on();
        for pause in pauses() {
            for id in std::mem::take(&mut waiting) {
                // An interrupted turn goes first, and waits for its client.
                if self.loaded().contains_key(&id) || self.restart_resumes.waits(&id) {
                    continue;
                }
                // Taken back, or held by a person, since the last try.
                let queue = self.queues.existing(&id);
                if !queue.is_some_and(|queue| queue.runs_on()) {
                    continue;
                }
                // Loading it starts the queue.
                let Err(error) = self.session_unattended(&id, OpenedFor::Queue).await else {
                    continue;
                };
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::queue::restart", session = %id, %error, "could not open a session to run its queue");
                match error.error_code() {
                    Some(ErrorCode::DaemonStopping) => return,
                    Some(ErrorCode::SessionNotFound) => {
                        if let Err(error) = self.queues.forget(&id) {
                            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::queue::restart", session = %id, %error, "could not delete a deleted session's queue");
                        }
                    }
                    // The process before this one may still have it.
                    Some(ErrorCode::SessionInUse) if pause.is_some() => waiting.push(id),
                    _ if pause.is_some() && may_pass(&error) => waiting.push(id),
                    _ => self.hold_queue_of(&id, Some(error.message)),
                }
            }
            if waiting.is_empty() || !self.pause(pause.unwrap_or_default()).await {
                return;
            }
        }
    }

    /// Waits for `pause`; `false` once the daemon stops.
    pub(super) async fn pause(&self, pause: Duration) -> bool {
        tokio::select! {
            biased;
            () = self.stopping.cancelled() => false,
            () = tokio::time::sleep(pause) => true,
        }
    }
}

#[cfg(test)]
#[path = "restart_tests.rs"]
mod tests;
