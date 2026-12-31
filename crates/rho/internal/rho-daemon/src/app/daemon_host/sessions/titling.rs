//! Naming a session, which its first prompt asks for: a request of its own
//! to a model, beside the turn.

use std::sync::{Arc, Weak};

use rho_sdk::CancellationToken;

use super::{
    super::jobs::{JobId, JobRegistry},
    LoadedSession,
};
use rho_sessions::app::session_runtime::TitleJob;

/// Runs `title`, the job naming `session`, beside its turn (see
/// [`report`]), until the daemon starts `stopping`: the session's
/// first prompt once it is loaded again asks for the title again.
pub(super) fn spawn(session: &Arc<LoadedSession>, title: TitleJob, stopping: &CancellationToken) {
    let naming = report(
        Arc::downgrade(session),
        Arc::clone(&session.jobs),
        session.job.clone(),
        title,
    );
    let stopping = stopping.clone();
    let job = session.job.clone();
    tokio::spawn(async move {
        tokio::select! {
            biased;
            () = stopping.cancelled() => {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::titling", %job, "gave up naming a session, to stop");
            }
            () = naming => {}
        }
    });
}

/// Generates the title the session's first prompt asked for, which saves
/// it, and tells the session's clients (#1670). It runs beside the turn
/// and lands seconds into it; a session the daemon unloaded by then is
/// titled all the same, with no clients to tell, and its job `job` in
/// `jobs` records the title for the job list. Holds the session weakly, so
/// a pending title never keeps an unloaded session's feed alive; a session
/// reloaded once the title saved starts its feed with it, and reports it on
/// attach.
async fn report(session: Weak<LoadedSession>, jobs: Arc<JobRegistry>, job: JobId, title: TitleJob) {
    let Some(title) = title.generate().await else {
        return;
    };
    match session.upgrade() {
        Some(session) => session.retitle(title),
        None => {
            jobs.set_title(&job, &title);
            super::marks::lists_changed();
        }
    }
}
