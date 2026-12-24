//! The job list the rails and the list of sessions read (`Read::Jobs`),
//! followed where the daemon can: one `rho/job/list` with `follow`, then each
//! `rho/job/changed` applied as it arrives, so a read is answered here
//! without asking the daemon. A daemon without
//! [`rho_protocol::DaemonFeature::JobChanges`] answers once, and each read
//! asks it again.
//!
//! While it follows, it also says which sessions call the person
//! (`calling_sessions.rs`).
//!
//! The follow lasts as long as the connection: its end closes the changes,
//! and the next read lists again on the next connection.

use std::sync::{Arc, Mutex, PoisonError};

use rho_protocol::{
    methods::{JobList, JobListQueried},
    DaemonFeature, FinishedJobs, JobListParams, JobListQuery, JobListResponse,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

use super::{
    calling_sessions::{CallingSessions, Wake},
    on_attachment, Target, LOST,
};
use crate::{
    app::daemon_client::{Daemon, Link},
    tui::{
        daemon_events::DaemonView, daemon_failure::DaemonFailure, daemon_jobs::apply_job_change,
    },
};

/// The control worker's job reads: the list a follow keeps current, while
/// one does.
#[derive(Default)]
pub(super) struct JobsFollow {
    /// Locked across a read that lists, so two reads at once start one
    /// follow, not two that replace each other.
    followed: tokio::sync::Mutex<Option<Followed>>,
}

/// A followed list, and the task that applies its changes, and says which
/// sessions call, until the connection ends.
struct Followed {
    list: Arc<Mutex<JobListResponse>>,
    /// Wakes what says which sessions call.
    wake: Arc<Wake>,
    applying: JoinHandle<()>,
}

/// What one `rho/job/list` answered.
enum Listed {
    /// Listed once, by a daemon that cannot follow it.
    Once(JobListResponse),
    Followed(Followed),
}

impl JobsFollow {
    /// The daemon's jobs: the followed list while a follow keeps it current,
    /// else a list asked where `target` says, or of whichever daemon runs
    /// while no session is followed, and followed when the daemon can.
    pub(super) async fn read(
        &self,
        mut target: watch::Receiver<Target>,
        daemon: &Daemon,
        views: &mpsc::UnboundedSender<DaemonView>,
    ) -> DaemonView {
        let mut followed = self.followed.lock().await;
        if let Some(view) = followed.as_ref().and_then(Followed::view) {
            return view;
        }
        *followed = None;
        let open = target.clone();
        let followed_session = match &*target.borrow() {
            Target::Attached { .. } | Target::Reconnecting => true,
            Target::Unopened | Target::Ended => false,
        };
        let answer = if followed_session {
            on_attachment(&mut target, |link, _| {
                ask(daemon, link, open.clone(), views)
            })
            .await
            .map(|(_, answer)| answer)
        } else {
            // Whichever daemon runs. This starts none: the person may have
            // just stopped it.
            match daemon.reach_running().await {
                Ok(link) => Some(ask(daemon, link, open, views).await),
                Err(error) => return DaemonView::Jobs(Err(error.brief())),
            }
        };
        DaemonView::Jobs(match answer {
            Some(Ok(Listed::Followed(follow))) => {
                let jobs = lock(&follow.list).jobs.clone();
                *followed = Some(follow);
                Ok(jobs)
            }
            Some(Ok(Listed::Once(list))) => Ok(list.jobs),
            Some(Err(error)) => Err(error.to_string()),
            None => Err(LOST.to_owned()),
        })
    }

    /// Looks again whether the sessions that call are still saved, which
    /// nothing says when one is deleted.
    pub(super) async fn recheck_calls(&self) {
        if let Some(followed) = &*self.followed.lock().await {
            followed.wake.look_again.notify_one();
        }
    }
}

impl Followed {
    /// The list as it is now; `None` once the connection ended, so nothing
    /// keeps it current.
    fn view(&self) -> Option<DaemonView> {
        (!self.applying.is_finished()).then(|| DaemonView::Jobs(Ok(lock(&self.list).jobs.clone())))
    }
}

impl Drop for Followed {
    fn drop(&mut self) {
        self.applying.abort();
    }
}

/// Lists the daemon's jobs on `link`, following them when it can. The
/// list of sessions says how the last turn ended, so the follow keeps
/// finished jobs.
async fn ask(
    daemon: &Daemon,
    link: Arc<Link>,
    target: watch::Receiver<Target>,
    views: &mpsc::UnboundedSender<DaemonView>,
) -> Result<Listed, DaemonFailure> {
    if !link.follows_jobs() {
        let list = link.ask::<JobList>(&JobListParams {}).await?;
        return Ok(Listed::Once(list));
    }
    // Routed before asking, so no change sent after the answer is lost.
    let (sender, mut changes) = mpsc::unbounded_channel();
    daemon.route_jobs(sender);
    let answer = link
        .ask::<JobListQueried>(&JobListQuery::following(FinishedJobs::Include))
        .await?;
    let list = Arc::new(Mutex::new(answer));
    let wake = Arc::new(Wake::default());
    // A daemon that does not say when a turn ended and who saw it since
    // leaves the TUI to notify of its own session as it did before.
    let calling = link
        .names(DaemonFeature::SessionSeen)
        .then(|| CallingSessions::new(Arc::clone(&list), target, views.clone()));
    let applying = tokio::spawn({
        let list = Arc::clone(&list);
        let wake = Arc::clone(&wake);
        let views = views.clone();
        async move {
            let apply = async {
                while let Some(changed) = changes.recv().await {
                    let parents = apply_job_change(&mut lock(&list), changed);
                    for parent in parents {
                        let _ = views.send(DaemonView::SubagentAdded(parent));
                    }
                    wake.changed.notify_one();
                }
            };
            let say_calls = async {
                match calling {
                    Some(calling) => calling.follow(&wake).await,
                    None => std::future::pending().await,
                }
            };
            // The end of the changes ends both, so nothing calls after it.
            tokio::select! {
                () = apply => {}
                () = say_calls => {}
            }
            let _ = views.send(DaemonView::SessionCalls(None));
        }
    });
    Ok(Listed::Followed(Followed {
        list,
        wake,
        applying,
    }))
}

pub(super) fn lock(list: &Mutex<JobListResponse>) -> std::sync::MutexGuard<'_, JobListResponse> {
    // `apply` only replaces, inserts and drops whole jobs, so a panic
    // cannot leave one half-written.
    list.lock().unwrap_or_else(PoisonError::into_inner)
}
