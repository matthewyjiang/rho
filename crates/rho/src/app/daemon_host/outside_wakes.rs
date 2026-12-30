//! What reaches the machine with no client attached: news of its sessions'
//! pull requests, its triggers, background tasks an earlier daemon lost, @s of
//! its bot, and messages a restart left waiting. Each runs in a task of its own.

use std::time::Duration;

impl super::DaemonHost {
    #[cfg(target_os = "linux")]
    pub(in crate::app) async fn scan_processes(&self) {
        self.sessions.scan_processes().await;
    }

    #[cfg(target_os = "linux")]
    pub(in crate::app) async fn recover_processes(&self, reconnect: Duration) {
        self.sessions.recover_processes(reconnect).await;
    }

    /// Polls the sessions' pull requests, tells their clients when they
    /// change, and tells a session's as its work is over, until the daemon
    /// starts stopping. News opens no closed session until clients had
    /// `reconnect` to come back after the daemon's start.
    pub(in crate::app) async fn poll_pull_requests(&self, reconnect: Duration) {
        self.sessions.poll_pull_requests(reconnect).await;
    }

    /// Runs the messages the last daemon left waiting as it restarted, in
    /// sessions no client opened within `reconnect`.
    pub(in crate::app) async fn run_saved_queues(&self, reconnect: Duration) {
        self.sessions.run_saved_queues(reconnect).await;
    }

    /// Runs the machine's triggers until the daemon starts stopping. As
    /// news, a run opens no closed session until clients had `reconnect`; one
    /// that gets a new session does not wait.
    pub(in crate::app) async fn run_triggers(&self, reconnect: Duration) {
        self.sessions.run_triggers(reconnect).await;
    }

    /// Wakes the closed sessions an earlier daemon's end took a background
    /// task from, until the daemon starts stopping. As news, it opens none
    /// until clients had `reconnect` to come back.
    pub(in crate::app) async fn wake_for_lost_tasks(&self, reconnect: Duration) {
        self.sessions.wake_for_lost_tasks(reconnect).await;
    }

    /// Keeps the machine's bot connected, and has its channels' sessions
    /// answer, until the daemon starts stopping.
    pub(in crate::app) async fn run_bot(&self) {
        self.sessions.run_bot().await;
    }
}
