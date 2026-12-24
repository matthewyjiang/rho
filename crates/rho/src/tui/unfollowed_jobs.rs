//! Reads the daemon's jobs for an open `/jobs` or list of sessions once this
//! TUI follows no session any more, as after the daemon stopped: the rails' reads
//! (`daemon_jobs.rs`) go with the followed session's requests, which ended
//! with it.

use std::{sync::Arc, time::Instant};

use rho_protocol::{methods::JobList, JobListParams, JobSummary};
use tokio::sync::oneshot::{self, error::TryRecvError};

use crate::{
    app::daemon_client::{Daemon, DaemonError},
    tui::daemon_jobs::RAIL_POLL,
};

type Answer = Result<Vec<JobSummary>, String>;

/// Asks a daemon that runs, at most once per [`RAIL_POLL`], and never
/// starts one: the person may have just stopped it.
pub(super) struct UnfollowedRead {
    daemon: Arc<Daemon>,
    asked: Option<Instant>,
    answer: Option<oneshot::Receiver<Answer>>,
}

impl Default for UnfollowedRead {
    fn default() -> Self {
        Self {
            daemon: Arc::new(Daemon::for_frontend_if_running()),
            asked: None,
            answer: None,
        }
    }
}

impl UnfollowedRead {
    /// The daemon it asks: whichever runs.
    pub(super) fn daemon(&self) -> Arc<Daemon> {
        Arc::clone(&self.daemon)
    }

    /// The answer that arrived since the last call, if one did; asks again
    /// when the next is due.
    pub(super) fn poll(&mut self) -> Option<Answer> {
        if let Some(answer) = &mut self.answer {
            match answer.try_recv() {
                Ok(answer) => {
                    self.answer = None;
                    return Some(answer);
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Closed) => self.answer = None,
            }
        }
        if self.asked.is_none_or(|asked| asked.elapsed() >= RAIL_POLL) {
            self.asked = Some(Instant::now());
            let (sender, answer) = oneshot::channel();
            self.answer = Some(answer);
            let daemon = Arc::clone(&self.daemon);
            tokio::spawn(async move {
                let listed = daemon.request::<JobList>(&JobListParams {}).await;
                let _ = sender.send(listed.map(|list| list.jobs).map_err(|error| match error {
                    DaemonError::Unreachable(error) => error.reason().to_owned(),
                    DaemonError::Request(error) => error.to_string(),
                }));
            });
        }
        None
    }
}
