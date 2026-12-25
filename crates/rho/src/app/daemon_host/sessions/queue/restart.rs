//! Running queues on in a daemon that was restarted or updated, with no
//! client connected.

use std::time::Duration;

use rho_protocol::ErrorCode;

use crate::app::daemon_host::sessions::{unattended::OpenedFor, Sessions};

impl Sessions {
    /// Opens each session whose queue the last daemon left to run on, once
    /// clients had `reconnect` to come back: one that does opens its session
    /// in the environment its person has, which this cannot. One at a time,
    /// as opening starts processes.
    pub(in crate::app::daemon_host) async fn run_saved_queues(&self, reconnect: Duration) {
        tokio::select! {
            () = self.stopping.cancelled() => return,
            () = tokio::time::sleep(reconnect) => {}
        }
        for id in self.queues.running_on() {
            // An interrupted turn goes first, and waits for its client.
            if self.loaded().contains_key(&id) || self.restart_resumes.waits(&id) {
                continue;
            }
            // Loading it starts the queue.
            let Err(error) = self.session_unattended(&id, OpenedFor::Queue).await else {
                continue;
            };
            match error.error_code() {
                Some(ErrorCode::DaemonStopping) => return,
                Some(ErrorCode::SessionNotFound) => {
                    if let Err(error) = self.queues.forget(&id) {
                        tracing::warn!(session = %id, %error, "could not delete a deleted session's queue");
                    }
                }
                _ => {
                    tracing::warn!(session = %id, %error, "could not open a session to run its queue");
                    self.hold_queue_of(&id, Some(error.message));
                }
            }
        }
    }
}
