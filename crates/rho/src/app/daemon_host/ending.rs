//! How the daemon begins to stop, restart or give way to another: its
//! sessions refuse new work and let their clients go before the transport
//! closes.

use rho_protocol::methods::DetachReason;
use tokio::time::Instant;

use super::{sessions::drain_timeout, DaemonHost};
use crate::daemon::Ending;

impl DaemonHost {
    /// Starts the daemon's stop: refuses new sessions and prompts, detaches
    /// every attached client as `daemon_stopping`, then requests the
    /// transport's `shutdown`, which closes the connections, each told how
    /// the daemon ends (`rho/daemon/stopping`). How every stop begins, from
    /// `rho/daemon/stop` or a signal.
    pub(in crate::app) fn begin_stop(&self) {
        self.begin(Ending::Stop);
    }

    /// Starts the daemon's restart, as [`Self::begin_stop`] starts its stop
    /// but telling clients `restarting`; the caller re-executes the daemon
    /// once its turns are stopped. The session turns it interrupts that may
    /// continue are marked for the re-executed daemon to continue (see
    /// `sessions/restart_resume.rs`).
    pub(in crate::app) fn begin_restart(&self) {
        self.begin(Ending::Restart);
    }

    /// Starts the daemon's stop for a client that has another daemon take
    /// its place, as [`Self::begin_stop`] does but telling clients so.
    pub(super) fn begin_replace(&self) {
        self.begin(Ending::Replace);
    }

    fn begin(&self, ending: Ending) {
        self.shutdown.request(ending, |ending| {
            // First: the stop waits for the requests under way, and one of
            // them may wait for a disk that hangs.
            let (_, timeout) = drain_timeout(ending);
            self.sessions.limit_waits(Instant::now() + timeout);
            // Before any turn stops, so the registry records each turn the
            // stop interrupts as this ending leaves it.
            self.jobs.stopping_for(ending);
            self.sessions.begin_stop(match ending {
                Ending::Stop | Ending::Replace => DetachReason::DaemonStopping,
                Ending::Restart => DetachReason::Restarting,
            });
        });
    }

    /// Stops the turns under way, waits for them to save, and records them
    /// interrupted; that wait's budget runs from `stop_requested`, or from
    /// this call for a restart. Waits too for the runtime install the stop
    /// cut short to kill its npm, a guest pack's to end, and the sign-ins of
    /// runtimes' agents to end theirs, and kept shells to hang up. Call once the transport stopped
    /// serving, before releasing the daemon lock.
    /// Returns whether all of it finished in time: a turn stuck past the
    /// budget still holds processes only exiting ends.
    pub(in crate::app) async fn stop_sessions(&self, stop_requested: Instant) -> bool {
        #[cfg(target_os = "linux")]
        let unbound = if self
            .sessions
            .stop_helpers
            .load(std::sync::atomic::Ordering::Acquire)
        {
            self.sessions.unbound_processes()
        } else {
            self.sessions.detach_processes();
            Vec::new()
        };
        let (drained, (), (), (), (), stopped) = tokio::join!(
            self.sessions.stop(self.shutdown.ending(), stop_requested),
            self.work.installs.stopped(),
            self.work.guest_installs.stopped(),
            self.logins.agents_stopped(),
            self.machine.shells().kept.stop(),
            async {
                #[cfg(target_os = "linux")]
                if !unbound.is_empty() {
                    let (_, limit) = drain_timeout(Ending::Stop);
                    let stop = self.sessions.stop_unbound_processes(unbound);
                    return tokio::time::timeout_at(stop_requested + limit, stop)
                        .await
                        .unwrap_or(false);
                }
                true
            }
        );
        drained && stopped
    }
}
