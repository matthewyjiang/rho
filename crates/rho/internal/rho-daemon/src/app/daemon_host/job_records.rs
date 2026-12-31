//! The daemon's job records as it starts: opened before it binds its
//! socket, with the turns the restart that ran it interrupted.

use std::{io, path::Path, sync::Arc};

use super::jobs::{JobRegistry, JobState, JobStore, JobSubject, TurnEnd};
use rho_daemon_link::daemon::DaemonLock;

impl super::DaemonHost {
    /// Waits until the disk has every job and pull request record. Call last,
    /// once nothing changes one any more: a restart in place drops nothing.
    pub(in crate::app) fn save_records(&self) {
        self.sessions.save_records();
    }
}

/// The daemon's job records, opened before the daemon binds its socket, so
/// a daemon that cannot keep records stops before any client reaches it.
pub(in crate::app) struct JobRecords {
    pub(super) jobs: Arc<JobRegistry>,
    pub(super) interrupted_by_restart: super::jobs::RestartWork,
}

impl JobRecords {
    /// Opens the records in the daemon's `state_dir`. Opening rewrites the records of turns an
    /// earlier daemon left open, and clears the marks of the turns a restart
    /// interrupted, so it takes the daemon lock, which guards that
    /// directory, as proof the caller holds it.
    pub(in crate::app) fn open(
        _held: &DaemonLock,
        state_dir: &Path,
        rho_home: &Path,
    ) -> io::Result<Self> {
        let store = JobStore::open(state_dir)?;
        let jobs = JobRegistry::open(store);
        for job in jobs.list() {
            let (JobSubject::Workflow { workflow_run }, JobState::Ended(TurnEnd::Interrupted)) =
                (job.subject, job.state)
            else {
                continue;
            };
            if let Err(error) = rho_workflow::driver::interrupt_run(rho_home, workflow_run) {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::job_records", %workflow_run, %error, "could not record interrupted workflow");
            }
        }
        // Taken at every start, so only the first daemon after a restart
        // continues what that restart interrupted, and only once.
        let interrupted_by_restart = jobs.take_restart_interrupted();
        Ok(Self {
            jobs: Arc::new(jobs),
            interrupted_by_restart,
        })
    }
}
