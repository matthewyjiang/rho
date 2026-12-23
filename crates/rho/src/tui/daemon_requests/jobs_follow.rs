//! The job list the rails and `/jobs` read (`Read::Jobs`), followed where
//! the daemon can: one `rho/job/list` with `follow`, then each
//! `rho/job/changed` applied as it arrives, so a read is answered here
//! without asking the daemon. A daemon without
//! [`rho_protocol::DaemonFeature::JobChanges`] answers once, and each read
//! asks it again.
//!
//! While it follows, it also says which sessions call the person
//! ([`Calling`]), whenever that differs from what it last said, so other
//! changes wake nobody.
//!
//! The follow lasts as long as the connection: its end closes the changes,
//! and the next read lists again on the next connection.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError},
};

use rho_protocol::{
    methods::{JobList, JobListQueried},
    ClientError, FinishedJobs, JobListParams, JobListQuery, JobListResponse, SessionId,
};
use tokio::{
    sync::{mpsc, watch, Notify},
    task::JoinHandle,
};

use super::{on_connection, Target, LOST};
use crate::{
    app::daemon_client::{Daemon, Link},
    session::Session,
    tui::{
        daemon_events::DaemonView,
        daemon_jobs::apply_job_change,
        session_states::{calling, Calling},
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

/// A followed list, and the task that applies its changes until the
/// connection ends.
struct Followed {
    list: Arc<Mutex<JobListResponse>>,
    /// Tells `applying` that the list was read, when it looks again at
    /// which sessions are still saved: nothing says that one was deleted.
    read: Arc<Notify>,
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
    /// else a list asked where `target` says, followed when the daemon can.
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
        // No session follows the daemon yet, so nothing else says why it
        // cannot be reached.
        if matches!(*target.borrow(), Target::Unopened) {
            if let Err(error) = daemon.link().await {
                return DaemonView::Jobs(Err(error.reason().to_owned()));
            }
        }
        let answer = on_connection(&mut target, daemon, |link| ask(daemon, link, views)).await;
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
}

impl Followed {
    /// The list as it is now; `None` once the connection ended, so nothing
    /// keeps it current.
    fn view(&self) -> Option<DaemonView> {
        if self.applying.is_finished() {
            return None;
        }
        self.read.notify_one();
        Some(DaemonView::Jobs(Ok(lock(&self.list).jobs.clone())))
    }
}

impl Drop for Followed {
    fn drop(&mut self) {
        self.applying.abort();
    }
}

/// Lists the daemon's jobs on `link`, following them when it can. `/jobs`
/// shows finished jobs too, so the follow keeps them.
async fn ask(
    daemon: &Daemon,
    link: Arc<Link>,
    views: &mpsc::UnboundedSender<DaemonView>,
) -> Result<Listed, ClientError> {
    if !link.follows_jobs() {
        let list = link.request::<JobList>(&JobListParams {}).await?;
        return Ok(Listed::Once(list));
    }
    // Routed before asking, so no change sent after the answer is lost.
    let (sender, mut changes) = mpsc::unbounded_channel();
    daemon.route_jobs(sender);
    let answer = link
        .request::<JobListQueried>(&JobListQuery::following(FinishedJobs::Include))
        .await?;
    let list = Arc::new(Mutex::new(answer));
    let read = Arc::new(Notify::new());
    let applying = tokio::spawn({
        let list = Arc::clone(&list);
        let read = Arc::clone(&read);
        let views = views.clone();
        async move {
            let mut calls = Calls::default();
            calls.tell(&list, Look::Again, &views).await;
            loop {
                let look = tokio::select! {
                    changed = changes.recv() => {
                        let Some(changed) = changed else { break };
                        let parents = apply_job_change(&mut lock(&list), changed);
                        for parent in parents {
                            let _ = views.send(DaemonView::SubagentAdded(parent));
                        }
                        Look::AtNew
                    }
                    () = read.notified() => Look::Again,
                };
                calls.tell(&list, look, &views).await;
            }
            let _ = views.send(DaemonView::Calls(None));
        }
    });
    Ok(Listed::Followed(Followed {
        list,
        read,
        applying,
    }))
}

/// Which sessions the follow last said call the person.
#[derive(Default)]
struct Calls {
    told: Option<Vec<Calling>>,
    /// Sessions whose files were there at the last look, and those whose
    /// were not, which never come back.
    saved: HashSet<SessionId>,
    deleted: HashSet<SessionId>,
}

/// Which sessions to look for on disk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    /// Those not looked for yet.
    AtNew,
    /// Those that were there too.
    Again,
}

impl Calls {
    /// Says which sessions of `list` call, if that changed.
    async fn tell(
        &mut self,
        list: &Mutex<JobListResponse>,
        look: Look,
        views: &mpsc::UnboundedSender<DaemonView>,
    ) {
        if look == Look::Again {
            self.saved.clear();
        }
        let mut unknown = Vec::new();
        let mut now = calling(&lock(list).jobs, |session| {
            if !self.saved.contains(session) && !self.deleted.contains(session) {
                unknown.push(session.clone());
            }
            !self.deleted.contains(session)
        });
        if !unknown.is_empty() {
            self.look_for(unknown).await;
            now.retain(|calling| !self.deleted.contains(&calling.session));
        }
        if self.told.as_ref() != Some(&now) {
            let _ = views.send(DaemonView::Calls(Some(now.clone())));
            self.told = Some(now);
        }
    }

    /// Looks for the files of `sessions`. One that cannot be looked for
    /// counts as there.
    async fn look_for(&mut self, sessions: Vec<SessionId>) {
        let ids: Vec<String> = sessions.iter().map(ToString::to_string).collect();
        let found = tokio::task::spawn_blocking(move || {
            crate::paths::rho_dir().map(|rho_home| Session::workspaces_of(&rho_home, &ids))
        })
        .await;
        let Ok(Ok(found)) = found else {
            self.saved.extend(sessions);
            return;
        };
        for (session, found) in sessions.into_iter().zip(found) {
            match found {
                Ok(None) => self.deleted.insert(session),
                Ok(Some(_)) | Err(_) => self.saved.insert(session),
            };
        }
    }
}

fn lock(list: &Mutex<JobListResponse>) -> std::sync::MutexGuard<'_, JobListResponse> {
    // `apply` only replaces, inserts and drops whole jobs, so a panic
    // cannot leave one half-written.
    list.lock().unwrap_or_else(PoisonError::into_inner)
}
