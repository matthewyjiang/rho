//! The work a restart of the daemon would cut short, which an upgrade, and
//! an update that restarts once idle, wait for, and a newer client is told
//! of.

use std::sync::Arc;

use super::{
    jobs::JobRegistry,
    logins::Logins,
    machine_shell::Shells,
    runtime_installs::RuntimeInstalls,
    sessions::{GuestInstalls, Sessions},
};

/// What the daemon looks at to count its work in progress.
#[derive(Clone)]
pub(super) struct Work {
    pub(super) shells: Shells,
    pub(super) jobs: Arc<JobRegistry>,
    pub(super) logins: Arc<Logins>,
    pub(super) sessions: Arc<Sessions>,
    pub(super) installs: Arc<RuntimeInstalls>,
    pub(super) guest_installs: Arc<GuestInstalls>,
}

impl Work {
    /// Everything a restart would cut short.
    pub(super) fn in_progress(&self) -> u64 {
        u64::try_from(self.jobs.in_progress() + self.outside_jobs()).unwrap_or(u64::MAX)
    }

    /// What it would cut short besides jobs in progress: logins, installs of
    /// runtimes and of the guest pack under way, sessions being opened, and
    /// sessions with work of their own.
    pub(super) fn outside_jobs(&self) -> usize {
        // Opens are read before loaded sessions: a session is loaded before
        // its open stops being counted, so one that finishes in between is
        // still seen.
        self.logins.under_way()
            + self.sessions.being_opened()
            + self.sessions.upgrade_blockers()
            + self.installs.under_way()
            + self.guest_installs.under_way()
            + self.shells.upgrade_blockers()
    }
}
