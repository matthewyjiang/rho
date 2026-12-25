//! Carrying out what a person answered about a setting that syncs, over the
//! same connection as the other control requests.

use std::{future::Future, sync::Arc};

use rho_protocol::ErrorCode;
use tokio::sync::{mpsc, watch};

use super::{on_connection, Target, LOST};
use crate::{
    app::{
        daemon_client::{Daemon, Link},
        machines_cli::and_list,
        machines_sync::{
            decide, follow_the_same, set_up, share, stop, Decision, Outcome, Setting, Started,
            Stop, SyncError, View,
        },
    },
    tui::{daemon_events::DaemonView, daemon_failure::DaemonFailure, sync_state::SyncUpdate},
};

/// What a person decided about syncing.
pub(in crate::tui) enum SyncChange {
    /// Turns it on here, and shares these settings, which the person was told
    /// of, if no other machine syncs.
    Start(Vec<Setting>),
    /// Shares `shown`, settings of `view` no machine shared yet.
    Share {
        view: Box<View>,
        shown: Vec<Setting>,
    },
    /// Follows the shared values that match this machine's but are written
    /// differently, so that nobody is asked about them later.
    FollowTheSame(Box<View>),
    /// Answers about settings, up to the first that fails.
    Settle(Vec<Settle>),
    /// Ends it as the person chose, about the setup they saw.
    Stop { view: Box<View>, how: Stop },
}

impl SyncChange {
    pub(super) async fn carry_out(
        self,
        target: &mut watch::Receiver<Target>,
        daemon: &Arc<Daemon>,
        views: &mpsc::UnboundedSender<DaemonView>,
    ) {
        match self {
            Self::Settle(settles) => {
                Settle::carry_out(settles, target, daemon, views).await;
            }
            Self::Stop { view, how } => {
                let _ = views.send(end_sync(&view, how, target, daemon).await);
                // If it was refused, the next question says what is so now.
                let _ = views.send(DaemonView::Sync(SyncUpdate::Changed));
            }
            Self::FollowTheSame(view) => {
                // The daemon tells what it changed. One that fails is still
                // there for the next time.
                let view = &*view;
                let _ = with_client(target, daemon, |link| async move {
                    follow_the_same(link.client(), view.clone()).await
                })
                .await;
            }
            // These wait for other machines, or write many settings, so they
            // run beside the other control requests rather than ahead of them.
            Self::Start(shown) => tell_set_up(/*seen*/ None, shown, target, daemon, views),
            Self::Share { view, shown } => tell_set_up(Some(view), shown, target, daemon, views),
        }
    }
}

/// Shares `shown`, settings of `seen`, turning syncing on first when there is
/// nothing `seen` yet, and tells `views` how this machine stands then.
fn tell_set_up(
    seen: Option<Box<View>>,
    shown: Vec<Setting>,
    target: &watch::Receiver<Target>,
    daemon: &Arc<Daemon>,
    views: &mpsc::UnboundedSender<DaemonView>,
) {
    let (mut target, daemon, views) = (target.clone(), Arc::clone(daemon), views.clone());
    tokio::spawn(async move {
        let (seen, shown) = (seen.as_deref(), &shown[..]);
        let done = with_client(&mut target, &daemon, |link| async move {
            let client = link.client();
            match seen {
                Some(seen) => share(client, seen, shown).await,
                None => match set_up(client).await? {
                    // Without any it was to join a machine that stopped
                    // meanwhile: the page says what sharing does, and asks.
                    Started::Alone(view) if !shown.is_empty() => share(client, &view, shown).await,
                    Started::Alone(view) | Started::Joined(view) => Ok(view),
                },
            }
        })
        .await;
        let (view, failure) = match done {
            Some(Ok(view)) => (Some(view), None),
            // It may have stopped halfway, so how it stands is read again.
            Some(Err(error)) => {
                let now = with_client(&mut target, &daemon, |link| async move {
                    View::read(link.client()).await
                })
                .await;
                (now.and_then(Result::ok), Some(error.to_string()))
            }
            None => (None, Some(LOST.to_owned())),
        };
        let _ = views.send(DaemonView::Sync(SyncUpdate::SetUp {
            view: view.map(Box::new),
            failure,
        }));
    });
}

/// One answer, about a setting as the person saw it.
#[derive(Debug)]
pub(in crate::tui) struct Settle {
    /// What the person saw: the daemon refuses the answer once that changed.
    pub(in crate::tui) view: View,
    pub(in crate::tui) setting: Setting,
    pub(in crate::tui) decision: Decision,
    /// Names the setting when it could not be done.
    pub(in crate::tui) label: String,
    /// The status once it is done.
    pub(in crate::tui) done: String,
    /// The same when only the other machines take it, as this one keeps its
    /// override; for a decision about all machines.
    pub(in crate::tui) elsewhere: Option<String>,
}

impl Settle {
    /// Carries `settles` out in turn, up to the first that fails, and tells
    /// `views` what came of each.
    async fn carry_out(
        settles: Vec<Self>,
        target: &mut watch::Receiver<Target>,
        daemon: &Daemon,
        views: &mpsc::UnboundedSender<DaemonView>,
    ) {
        for settle in settles {
            let decided = settle.decide(target, daemon).await;
            let failed = decided.is_err();
            let _ = views.send(decided.map_or_else(|failed| *failed, DaemonView::Status));
            if failed {
                return;
            }
        }
    }

    /// The status once it is done, or what says that it isn't.
    async fn decide(
        &self,
        target: &mut watch::Receiver<Target>,
        daemon: &Daemon,
    ) -> Result<String, Box<DaemonView>> {
        let Self {
            view,
            setting,
            decision,
            label,
            done,
            elsewhere,
        } = self;
        let this = &view.this_machine.name;
        let answer = with_client(target, daemon, |link| async move {
            decide(link.client(), view, setting, decision).await
        })
        .await;
        let failed = match answer {
            Some(Ok(Outcome::Done)) => return Ok(done.clone()),
            Some(Ok(Outcome::KeptHere { here })) => {
                let elsewhere = elsewhere.as_ref().unwrap_or(done);
                return Ok(format!("{elsewhere}; {this} keeps {here}"));
            }
            // Shared with all machines, but not in force here yet.
            Some(Ok(Outcome::Waits(why))) => return Ok(format!("{done}; {}", why.text(this))),
            // The person opens the question themselves, from the row.
            Some(Ok(Outcome::NeedsAnswer)) => {
                let elsewhere = elsewhere.as_ref().unwrap_or(done);
                return Ok(format!("{elsewhere}; choose for {this} in /machines"));
            }
            Some(Ok(Outcome::Moved(_))) | Some(Err(SyncError::Changed)) => {
                DaemonView::Status(format!("{label} changed meanwhile; try again"))
            }
            Some(Err(error)) if error.may_retry() => {
                DaemonView::Status(format!("could not change {label}: {error}"))
            }
            Some(Err(error)) => DaemonView::Error(format!("could not change {label}: {error}")),
            None => DaemonView::Error(format!("could not change {label}: {LOST}")),
        };
        Err(Box::new(failed))
    }
}

async fn end_sync(
    view: &View,
    how: Stop,
    target: &mut watch::Receiver<Target>,
    daemon: &Daemon,
) -> DaemonView {
    let this = &view.this_machine.name;
    let could_not =
        |why: &str| DaemonView::Error(format!("could not stop syncing on {this}: {why}"));
    let stopped = with_client(target, daemon, |link| async move {
        stop(link.client(), view, how).await
    })
    .await;
    match stopped {
        Some(Ok(kept)) => {
            let mut said = format!("stopped syncing on {this}");
            if how.restore {
                said.push_str(" and restored the values that syncing replaced");
            }
            if !kept.is_empty() {
                said.push_str(&format!(
                    "; not restored: {}",
                    and_list(kept.iter().cloned())
                ));
            }
            if how.everywhere {
                let others = view.others().join(", ");
                said.push_str(&format!("; asked {others} to stop too"));
            }
            // A status goes away by itself, and these need a look.
            match kept.is_empty() {
                true => DaemonView::Status(said),
                false => DaemonView::Notice(said),
            }
        }
        // Not asked again by itself: an Enter meant for the first question
        // could answer the second.
        Some(Err(error @ SyncError::RestoreChanged)) => {
            could_not(&format!("{error}; choose again"))
        }
        Some(Err(error)) => could_not(&error.to_string()),
        None => could_not(LOST),
    }
}

/// [`on_connection`] for a step of [`crate::app::machines_sync`], which has
/// errors of its own.
pub(super) async fn with_client<T, F, Fut>(
    target: &mut watch::Receiver<Target>,
    daemon: &Daemon,
    mut send: F,
) -> Option<Result<T, SyncError>>
where
    F: FnMut(Arc<Link>) -> Fut,
    Fut: Future<Output = Result<T, SyncError>>,
{
    let answer = on_connection(target, daemon, |link| {
        let asked = send(link);
        async move {
            match asked.await {
                // Sent again once the daemon is back.
                Err(SyncError::Daemon(error))
                    if error.error_code() == Some(ErrorCode::DaemonStopping) =>
                {
                    Err(DaemonFailure::from(error))
                }
                answer => Ok(answer),
            }
        }
    })
    .await?;
    // Before the session opened, nothing leads to the daemon that comes back.
    answer.ok()
}
