//! The job list the rails and the list of sessions read (`Read::Jobs`),
//! followed where the daemon can: one `rho/job/list` with `follow`, then each
//! `rho/job/changed` applied as it arrives, so a read is answered here
//! without asking the daemon. A daemon without
//! [`rho_protocol::DaemonFeature::JobChanges`] answers once, and each read
//! asks it again.
//!
//! It counts the time of running turns itself (`counted_jobs.rs`). That
//! count may stop while the machine sleeps, so a read after that follows
//! the list again.
//!
//! While it follows, it also says which sessions call the person
//! (`calling_sessions.rs`).
//!
//! The follow lasts as long as the connection: its end closes the changes,
//! and the next read lists again on the next connection.

use crate::tui::daemon_failure::{ask_on, reach_running};
use std::sync::{Arc, Mutex, PoisonError};

use rho_protocol::{
    methods::{JobList, JobListQueried},
    DaemonFeature, FinishedJobs, JobListParams, JobListQuery, JobListResponse, JobSummary,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

use super::{
    calling_sessions::CallingSessions,
    counted_jobs::{Clock, CountedJobs, Now},
    on_attachment, Target, LOST,
};
use crate::tui::{daemon_events::DaemonView, daemon_failure::DaemonFailure};
use rho_daemon_link::daemon_client::{Daemon, Link};

/// The control worker's job reads: the list a follow keeps current, while
/// one does.
#[derive(Default)]
pub(super) struct JobsFollow {
    /// Locked across a read that lists, so two reads at once start one
    /// follow, not two that replace each other.
    followed: tokio::sync::Mutex<Option<Followed>>,
    clock: Clock,
}

/// A followed list, and the task that applies its changes, and says which
/// sessions call, until the connection ends.
struct Followed {
    list: Arc<Mutex<CountedJobs>>,
    /// When it was asked for, so a sleep while the answer is on its way
    /// counts too.
    since: Now,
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
        target: watch::Receiver<Target>,
        daemon: &Daemon,
        views: &mpsc::UnboundedSender<DaemonView>,
    ) -> DaemonView {
        let mut followed = self.followed.lock().await;
        let now = self.clock.now();
        if let Some(jobs) = followed.as_ref().and_then(|followed| followed.jobs(now)) {
            return DaemonView::Jobs(Ok(jobs));
        }
        // Set while a follow is replaced whose connection still stands: it
        // ends without saying that no one says which sessions call.
        let replaced = followed
            .take()
            .is_some_and(|followed| !followed.applying.is_finished());
        let view = self.follow(&mut followed, target, daemon, views).await;
        if replaced && followed.is_none() {
            let _ = views.send(DaemonView::SessionCalls(None));
        }
        view
    }

    /// Lists the jobs as [`Self::read`] says, into `followed` when the
    /// daemon follows them.
    async fn follow(
        &self,
        followed: &mut Option<Followed>,
        mut target: watch::Receiver<Target>,
        daemon: &Daemon,
        views: &mpsc::UnboundedSender<DaemonView>,
    ) -> DaemonView {
        let open = target.clone();
        let followed_session = match &*target.borrow() {
            Target::Attached { .. } | Target::Reconnecting => true,
            Target::Unopened | Target::Ended => false,
        };
        let answer = if followed_session {
            on_attachment(&mut target, |link, _| {
                ask(daemon, link, open.clone(), views, &self.clock)
            })
            .await
            .map(|(_, answer)| answer)
        } else {
            // Whichever daemon runs. This starts none: the person may have
            // just stopped it.
            match reach_running(daemon).await {
                Ok(link) => Some(ask(daemon, link, open, views, &self.clock).await),
                Err(error) => return DaemonView::Jobs(Err(error.brief())),
            }
        };
        DaemonView::Jobs(match answer {
            Some(Ok(Listed::Followed(follow))) => {
                let jobs = lock(&follow.list).at(self.clock.now().counted);
                *followed = Some(follow);
                Ok(jobs)
            }
            Some(Ok(Listed::Once(list))) => Ok(list.jobs),
            Some(Err(error)) => Err(error.to_string()),
            None => Err(LOST.to_owned()),
        })
    }
}

impl Followed {
    /// The jobs at `now`; `None` once the connection ended, so nothing
    /// keeps them current, or the machine slept, so their times may be
    /// behind.
    fn jobs(&self, now: Now) -> Option<Vec<JobSummary>> {
        (!self.applying.is_finished() && !self.since.slept_until(now))
            .then(|| lock(&self.list).at(now.counted))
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
    clock: &Clock,
) -> Result<Listed, DaemonFailure> {
    if !link.follows_jobs() {
        let list = ask_on::<JobList>(&link, &JobListParams {}).await?;
        return Ok(Listed::Once(list));
    }
    // Routed before asking, so no change sent after the answer is lost.
    let (sender, mut changes) = mpsc::unbounded_channel();
    daemon.route_jobs(sender);
    let since = clock.now();
    let query = JobListQuery::following(FinishedJobs::Include).counting_turn_time();
    let mut answer = ask_on::<JobListQueried>(&link, &query).await?;
    // What came before the answer is of an earlier follow, and may be older
    // than it. A change that came right after can't be told from it, so
    // then the list read next, which holds that change, stands instead.
    link.fence().await;
    let mut unclear = false;
    while changes.try_recv().is_ok() {
        unclear = true;
    }
    if unclear {
        answer = ask_on::<JobList>(&link, &JobListParams {}).await?;
    }
    let list = Arc::new(Mutex::new(CountedJobs::new(answer, clock.now().counted)));
    // A daemon that does not say when a turn ended and who saw it since
    // leaves the TUI to notify of its own session as it did before.
    let mut calling = link
        .names(DaemonFeature::SessionSeen)
        .then(|| CallingSessions::new(target, views.clone()));
    let applying = tokio::spawn({
        let list = Arc::clone(&list);
        let views = views.clone();
        let clock = clock.clone();
        async move {
            loop {
                if let Some(calling) = &mut calling {
                    calling.tell(lock(&list).as_sent());
                }
                let Some(changed) = changes.recv().await else {
                    break;
                };
                let parents = lock(&list).apply(changed, clock.now().counted);
                for parent in parents {
                    let _ = views.send(DaemonView::SubagentAdded(parent));
                }
            }
            let _ = views.send(DaemonView::SessionCalls(None));
        }
    });
    Ok(Listed::Followed(Followed {
        list,
        since,
        applying,
    }))
}

fn lock(list: &Mutex<CountedJobs>) -> std::sync::MutexGuard<'_, CountedJobs> {
    // `apply` only replaces, inserts and drops whole jobs, so a panic
    // cannot leave one half-written.
    list.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "jobs_follow_tests.rs"]
mod tests;
