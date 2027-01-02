//! The kinds of a session's background work whose finished results a turn
//! boundary delivers to its model, behind one seam: a subagent's result, a
//! workflow run's, a background process's, an action on an A2UI surface,
//! news of a watched pull request, the run of a trigger, the end of a turn the session started
//! in another session, and the answer to a question it asked without
//! waiting.
//!
//! A boundary [reserves](BoundarySource::reserve) what each source holds,
//! offers it to the run, and [commits](Reserved::commit) it once the run
//! applied it. A reservation dropped uncommitted puts its results back,
//! and each source orders them again as it always does, so a boundary the
//! run rejected loses nothing. Which work holds a prompt open,
//! or keeps an idle session's wake armed, stays each host's policy.

use std::{future::Future, pin::Pin, time::Instant};

use crate::{
    app::{
        lost_work::{LostBatch, LostInbox},
        peer_sessions::{PeerBatch, PeerInbox},
        self_questions::{AnswerBatch, AnswerInbox},
        session_runtime::BackgroundWait,
        subagent_manager::{SubagentManager, SubagentNotification},
        triggers::{RunBatch, TriggerInbox},
    },
    tools::{
        process::{ProcessManager, ProcessNotification},
        ui::{SurfaceAction, SurfaceHost},
        workflow_tracker::{WorkflowNotification, WorkflowRunTracker},
    },
};
use rho_pull_requests::{NewsBatch, PullRequestInbox};

/// A future that resolves once a source's result may have arrived.
pub(crate) type Arrival = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// One kind of a session's background work, as a boundary takes it. Cheap
/// to clone; clones share the work.
#[derive(Clone)]
pub enum BoundarySource {
    /// The subagents of session `session`. Boxed: the manager is far larger
    /// than any other source.
    Subagents {
        manager: Box<SubagentManager>,
        session: String,
    },
    /// The workflow runs of session `session`.
    Workflows {
        tracker: WorkflowRunTracker,
        session: String,
    },
    Processes(ProcessManager),
    /// Work an earlier daemon's end took from the session.
    LostWork(LostInbox),
    Surfaces(SurfaceHost),
    PullRequests(PullRequestInbox),
    Triggers(TriggerInbox),
    /// Notices of turns the session started in other sessions.
    Peers(PeerInbox),
    /// Answers to the questions the session asked without waiting.
    Answers(AnswerInbox),
}

impl BoundarySource {
    /// Resolves once a result may have arrived from now on, subscribed
    /// when called, not at the first poll. A subagent's notice and a
    /// service's exit resolve it too, though neither is a result: callers
    /// look again.
    pub fn arrived(&self) -> Arrival {
        match self {
            Self::Subagents { manager, .. } => Box::pin(manager.parent_wake()),
            Self::Workflows { tracker, .. } => Box::pin(tracker.notified_owned()),
            Self::Processes(processes) => Box::pin(processes.notified_owned()),
            // They waited before the session loaded; none arrives after.
            Self::LostWork(_) => Box::pin(std::future::pending()),
            Self::Surfaces(surfaces) => Box::pin(surfaces.acted_owned()),
            Self::PullRequests(inbox) => Box::pin(inbox.news_owned()),
            Self::Triggers(inbox) => Box::pin(inbox.arrived_owned()),
            Self::Peers(inbox) => Box::pin(inbox.arrived_owned()),
            Self::Answers(inbox) => Box::pin(inbox.arrived_owned()),
        }
    }

    /// Whether the source holds a run open that waits as `wait` says for
    /// the work it started since `started`: a finished result no boundary
    /// took, a subagent still running unless the host starts the turn that
    /// takes its result, and, where the run waits for its work, a workflow
    /// or process task it started.
    pub(crate) fn outstanding(&self, wait: BackgroundWait, started: Instant) -> bool {
        let holds = match wait {
            BackgroundWait::HoldPrompt => true,
            BackgroundWait::HostTurns => false,
        };
        match self {
            Self::Subagents { manager, session } => match wait {
                BackgroundWait::HoldPrompt => manager.has_active_or_pending_notification(session),
                BackgroundWait::HostTurns => false,
            },
            Self::Workflows { tracker, session } => {
                tracker.has_pending_notification(session)
                    || (holds && tracker.has_live_started_since(session, started))
            }
            Self::Processes(processes) => {
                processes.has_pending_notification()
                    || (holds && processes.has_live_task_started_since(started))
            }
            Self::LostWork(inbox) => inbox.has_any(),
            Self::Surfaces(surfaces) => surfaces.has_action(),
            Self::PullRequests(inbox) => inbox.has_news(),
            Self::Triggers(inbox) => inbox.has_runs(),
            Self::Peers(inbox) => inbox.has_notices(),
            Self::Answers(inbox) => inbox.has_answers(),
        }
    }

    /// Takes every result the source holds for a boundary to offer. Call
    /// under the delivery lock (`notification_delivery::lock`), which nothing
    /// may wait for the disk with: `runs` are the triggers', taken before.
    pub(crate) fn reserve(&self, runs: &mut RunBatch) -> Reserved {
        match self {
            Self::Subagents { manager, session } => {
                Reserved::Subagents(manager.clone(), manager.take_notifications(session))
            }
            Self::Workflows { tracker, session } => {
                Reserved::Workflows(tracker.clone(), tracker.take_notifications(session))
            }
            Self::Processes(processes) => {
                Reserved::Processes(processes.clone(), processes.take_notifications())
            }
            Self::LostWork(inbox) => Reserved::LostWork(inbox.clone(), inbox.take()),
            Self::Surfaces(surfaces) => {
                Reserved::Surfaces(surfaces.clone(), surfaces.take_actions())
            }
            Self::PullRequests(inbox) => Reserved::PullRequests(inbox.clone(), inbox.take_news()),
            Self::Triggers(inbox) => Reserved::Triggers(inbox.clone(), std::mem::take(runs)),
            Self::Peers(inbox) => Reserved::Peers(inbox.clone(), inbox.take()),
            Self::Answers(inbox) => Reserved::Answers(inbox.clone(), inbox.take()),
        }
    }
}

/// Resolves once any of `sources` may have a result, or never without one.
pub fn any_arrived(sources: impl IntoIterator<Item = Arrival>) -> Arrival {
    let arrivals: Vec<Arrival> = sources.into_iter().collect();
    if arrivals.is_empty() {
        return Box::pin(std::future::pending());
    }
    Box::pin(async move {
        futures_util::future::select_all(arrivals).await;
    })
}

/// The results one boundary took from one source, beside that source.
/// Dropped uncommitted, it puts them back.
pub(crate) enum Reserved {
    Subagents(Box<SubagentManager>, Vec<SubagentNotification>),
    Workflows(WorkflowRunTracker, Vec<WorkflowNotification>),
    Processes(ProcessManager, Vec<ProcessNotification>),
    LostWork(LostInbox, LostBatch),
    Surfaces(SurfaceHost, Vec<SurfaceAction>),
    PullRequests(PullRequestInbox, NewsBatch),
    Triggers(TriggerInbox, RunBatch),
    Peers(PeerInbox, PeerBatch),
    Answers(AnswerInbox, AnswerBatch),
}

impl Reserved {
    /// Whether it holds no result.
    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Self::Subagents(_, results) => results.is_empty(),
            Self::Workflows(_, results) => results.is_empty(),
            Self::Processes(_, results) => results.is_empty(),
            Self::LostWork(_, lost) => lost.is_empty(),
            Self::Surfaces(_, actions) => actions.is_empty(),
            Self::PullRequests(_, news) => news.is_empty(),
            Self::Triggers(_, runs) => runs.is_empty(),
            Self::Peers(_, notices) => notices.is_empty(),
            Self::Answers(_, answers) => answers.is_empty(),
        }
    }

    /// The input that offers the results goes to a run that acts on them
    /// as soon as it accepts them, before its host learns so and commits
    /// them ([`Self::commit`]). A started session's notice counts from now
    /// as heard by the turn (see [`PeerInbox::offered`]), and triggers' runs
    /// are in what is saved of the session from now; every other result waits
    /// for the commit.
    pub(crate) fn offered(&self) {
        match self {
            Self::Peers(inbox, notices) => inbox.offered(notices),
            Self::Triggers(inbox, runs) => inbox.offered(runs),
            Self::Subagents(..)
            | Self::Workflows(..)
            | Self::Processes(..)
            | Self::LostWork(..)
            | Self::Surfaces(..)
            | Self::PullRequests(..)
            | Self::Answers(..) => {}
        }
    }

    /// The run applied the input that offered the results: they are
    /// delivered. Pull request news is also removed from disk now, and only
    /// now, so a crash before this delivers it again rather than never;
    /// triggers' runs, subagents' and workflows' results and processes' ends once the
    /// conversation is saved with them (see `app::lost_work`).
    pub(crate) fn commit(&mut self) {
        match self {
            Self::Subagents(manager, results) => {
                manager.delivered(results);
                results.clear();
            }
            Self::Workflows(tracker, results) => {
                tracker.delivered(results);
                results.clear();
            }
            Self::Processes(processes, results) => {
                processes.delivered(results);
                results.clear();
            }
            Self::LostWork(inbox, lost) => inbox.commit(lost),
            Self::Surfaces(_, actions) => actions.clear(),
            Self::PullRequests(inbox, news) => {
                inbox.acknowledge(news);
                *news = NewsBatch::default();
            }
            Self::Triggers(inbox, runs) => inbox.commit(runs),
            Self::Peers(inbox, notices) => inbox.commit(notices),
            Self::Answers(_, answers) => answers.commit(),
        }
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        match self {
            Self::Subagents(manager, results) => manager.restore_notifications(results),
            Self::Workflows(tracker, results) => tracker.restore_notifications(results),
            Self::Processes(processes, results) => processes.restore_notifications(results),
            Self::LostWork(inbox, lost) => inbox.restore(lost),
            Self::Surfaces(surfaces, actions) => surfaces.restore_actions(actions),
            Self::PullRequests(inbox, news) => inbox.restore_news(news),
            Self::Triggers(inbox, runs) => inbox.restore(runs),
            Self::Peers(inbox, notices) => inbox.restore(notices),
            Self::Answers(inbox, answers) => inbox.restore(answers),
        }
    }
}
