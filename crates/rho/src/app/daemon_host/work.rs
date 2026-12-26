//! The work a restart of the daemon would cut short, which an upgrade, and
//! an update that restarts once idle, wait for, and a newer client is told
//! of.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use super::{
    jobs::JobRegistry,
    logins::Logins,
    runtime_installs::RuntimeInstalls,
    sessions::{GuestInstalls, Sessions},
};

/// What the daemon looks at to count its work in progress.
#[derive(Clone)]
pub(super) struct Work {
    pub(super) jobs: Arc<JobRegistry>,
    pub(super) logins: Arc<Logins>,
    pub(super) sessions: Arc<Sessions>,
    pub(super) installs: Arc<RuntimeInstalls>,
    pub(super) guest_installs: Arc<GuestInstalls>,
    pub(super) moves: Moves,
}

/// Moves of old services into rho's own under way.
#[derive(Clone, Default)]
pub(super) struct Moves(Arc<AtomicUsize>);

impl Moves {
    /// One is under way until what this returns drops.
    pub(super) fn begin(&self) -> MoveUnderWay {
        self.0.fetch_add(1, Ordering::SeqCst);
        MoveUnderWay(Arc::clone(&self.0))
    }

    fn under_way(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

pub(super) struct MoveUnderWay(Arc<AtomicUsize>);

impl Drop for MoveUnderWay {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Work {
    /// Everything a restart would cut short.
    pub(super) fn in_progress(&self) -> u64 {
        u64::try_from(self.jobs.in_progress() + self.outside_jobs()).unwrap_or(u64::MAX)
    }

    /// What it would cut short besides jobs in progress: logins, installs of
    /// runtimes and of the guest pack under way, moves of old services, sessions
    /// being opened, and sessions with work of their own.
    pub(super) fn outside_jobs(&self) -> usize {
        // Opens are read before loaded sessions: a session is loaded before
        // its open stops being counted, so one that finishes in between is
        // still seen.
        self.logins.under_way()
            + self.sessions.being_opened()
            + self.sessions.upgrade_blockers()
            + self.installs.under_way()
            + self.guest_installs.under_way()
            + self.moves.under_way()
    }
}
