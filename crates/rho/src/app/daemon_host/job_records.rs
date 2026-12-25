//! The daemon's job records as it starts: opened before it binds its
//! socket, with the turns the restart that ran it interrupted.

use std::{io, path::Path, sync::Arc};

use super::jobs::{JobRegistry, JobStore};
use crate::daemon::DaemonLock;

/// How the daemon process started, which decides whether it continues the
/// turns its predecessor's restart interrupted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Startup {
    /// Anew: after a stop, a crash, or a restart that exited instead of
    /// re-executing, as one whose turns did not save in time does.
    Fresh,
    /// Run by its predecessor's restart in place, `rho daemon restart` or
    /// an upgrade, which handed it the daemon lock (`--exec-handoff`).
    RestartedInPlace,
}

/// The daemon's job records, opened before the daemon binds its socket, so
/// a daemon that cannot keep records stops before any client reaches it.
pub(in crate::app) struct JobRecords {
    pub(super) jobs: Arc<JobRegistry>,
    /// The sessions whose turn the restart that ran this daemon interrupted,
    /// which it continues; none for a [`Startup::Fresh`] daemon.
    pub(super) interrupted_by_restart: Vec<rho_sdk::SessionId>,
}

impl JobRecords {
    /// Opens the records in the daemon's `state_dir`, for a daemon that
    /// started as `startup` says. Opening rewrites the records of turns an
    /// earlier daemon left open, and clears the marks of the turns a restart
    /// interrupted, so it takes the daemon lock, which guards that
    /// directory, as proof the caller holds it.
    pub(in crate::app) fn open(
        _held: &DaemonLock,
        state_dir: &Path,
        startup: Startup,
    ) -> io::Result<Self> {
        let store = JobStore::open(state_dir)?;
        let jobs = JobRegistry::open(store);
        // Taken at every start, so only the daemon a restart re-executed
        // continues what that restart interrupted, and only once.
        let marked = jobs.take_restart_interrupted();
        let interrupted_by_restart = match startup {
            Startup::Fresh => Vec::new(),
            Startup::RestartedInPlace => marked,
        };
        Ok(Self {
            jobs: Arc::new(jobs),
            interrupted_by_restart,
        })
    }
}

impl super::DaemonHost {
    /// Puts every job record still queued on disk. Call last, once nothing
    /// changes a job any more, before the process ends or starts anew.
    pub(in crate::app) async fn flush_job_records(&self) {
        self.jobs.flush().await;
    }
}
