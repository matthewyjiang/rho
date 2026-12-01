//! What a session's in-process subagents share with the host that runs the
//! session.
//!
//! Most hosts run each session's subagents, and the agent nodes of the
//! workflow runs it starts, on a pool of their own sized by the config's
//! `agent_concurrency`. The daemon shares one pool across every session it
//! hosts, so the budget is daemon-wide, and hears of each subagent and
//! workflow run so it can list the run as a child job of its session's
//! (#1658).

mod external_run_file;

use std::{path::PathBuf, sync::Arc};

use external_run_file::ExternalRunFile;
pub(crate) use external_run_file::ExternalRunRecord;

use rho_protocol::{SessionEvent as WireEvent, SessionOptions};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use super::{
    agent_concurrency::{AgentConcurrency, QueueWatch},
    agent_executor::AgentRunHandle,
    session_events::{external_options, ExternalEvents},
};
use crate::{
    cli_runtime::status_sink::RunObserver,
    permission::PermissionMode,
    run_artifacts::{AttachmentEvent, RunArtifactIdentity},
    subagent::RunStatus,
    workflow::RunId,
};

/// Where a session's in-process agent runs take capacity, its subagents and
/// its workflow runs' agent nodes, and who else hears of them.
#[derive(Clone)]
pub(crate) enum SubagentPool {
    /// The session's own pool, sized by its config's `agent_concurrency`;
    /// nobody else hears of its runs.
    Own,
    /// A pool the host shares across its sessions, and the observer of the
    /// runs started here.
    Shared {
        concurrency: AgentConcurrency,
        observer: Arc<dyn ChildObserver>,
    },
}

impl SubagentPool {
    /// The pool runs take capacity from, an own one sized to
    /// `agent_concurrency`, and the observer that hears of them, if any.
    pub(crate) fn into_parts(
        self,
        agent_concurrency: usize,
    ) -> (AgentConcurrency, Option<Arc<dyn ChildObserver>>) {
        match self {
            Self::Own => (AgentConcurrency::from_config(agent_concurrency), None),
            Self::Shared {
                concurrency,
                observer,
            } => (concurrency, Some(observer)),
        }
    }

    /// The pool workflow run `run`'s agent nodes take capacity from: this
    /// one, whose observer hears of the run first and returns the observer
    /// of its nodes, and where to report how the run ended, if anyone
    /// follows it.
    pub(crate) fn host_workflow(
        self,
        run: StartedWorkflow,
    ) -> (Self, Option<tokio::sync::oneshot::Sender<WorkflowEnd>>) {
        match self {
            Self::Own => (Self::Own, None),
            Self::Shared {
                concurrency,
                observer,
            } => {
                let HostedWorkflow { observer, end } = observer.workflow_started(run);
                (
                    Self::Shared {
                        concurrency,
                        observer,
                    },
                    Some(end),
                )
            }
        }
    }
}

impl std::fmt::Debug for SubagentPool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Own => formatter.write_str("Own"),
            Self::Shared { concurrency, .. } => formatter
                .debug_struct("Shared")
                .field("limit", &concurrency.total_limit())
                .finish_non_exhaustive(),
        }
    }
}

/// Hears of the subagent and workflow runs a session starts, and of the
/// agent node runs of those workflow runs. The daemon implements it to
/// record each run as a child job of the job that started it.
///
/// Both methods are called on the task that starts the run and must return
/// promptly; implementors follow the run on a task of their own.
pub(crate) trait ChildObserver: Send + Sync {
    /// Called right after the run is spawned, possibly before it has
    /// capacity and possibly after it already ended.
    fn subagent_started(&self, run: StartedSubagent);

    /// Called before the run is driven. Returns the observer of the run's
    /// agent node runs, and where the run reports how it ended. Workflow
    /// agent nodes start no workflow runs, so the returned observer only
    /// hears [`Self::subagent_started`].
    fn workflow_started(&self, run: StartedWorkflow) -> HostedWorkflow;
}

/// What a child run tells the observer that follows it (#1668): a Rho
/// child's session, or the one a run on an external agent runtime is
/// followed under ([`ExternalRunFeed`]).
pub(crate) enum ChildEvent {
    /// The run opened its session, which runs with `options` as the agent
    /// whose id is `agent`. Sent once, before any [`Self::Session`].
    Opened {
        options: Box<SessionOptions>,
        agent: String,
    },
    /// One event of the run's session, as the daemon protocol's.
    Session(WireEvent),
}

/// Where a child run sends its [`ChildEvent`]s. Unbounded: the observer
/// drains it on a task of its own into a stream that bounds what it keeps.
pub(crate) type ChildEventSender = UnboundedSender<ChildEvent>;

/// The observer's end of a [`ChildEventSender`].
pub(crate) type ChildEvents = UnboundedReceiver<ChildEvent>;

/// Tells a run's observer what a run on an external agent runtime records,
/// as the events of the session it is followed under: opens that session
/// with the run's first recorded event, its prompt, once the run has
/// capacity and starts.
pub(crate) struct ExternalRunFeed {
    events: ChildEventSender,
    /// The session's opening, until it is sent.
    opening: Option<ChildEvent>,
    mapped: ExternalEvents,
    /// The session's file, until the run ends ([`Self::saved_as`]).
    file: Option<ExternalRunFile>,
    /// The run's prompt, its first recorded event.
    prompt: Option<String>,
}

impl ExternalRunFeed {
    /// What follows a run of the agent bound as `identity`, in permission
    /// mode `mode`, for an observer that hears its events on `events`;
    /// `None` when nobody follows the run.
    pub(crate) fn of(
        events: Option<ChildEventSender>,
        identity: &RunArtifactIdentity,
        mode: PermissionMode,
    ) -> Option<Self> {
        let events = events?;
        Some(Self {
            events,
            opening: Some(ChildEvent::Opened {
                options: Box::new(external_options(
                    &identity.provider,
                    identity.model.as_deref(),
                    mode.into(),
                )),
                agent: identity.agent_id.clone(),
            }),
            mapped: ExternalEvents::default(),
            file: None,
            prompt: None,
        })
    }

    /// The feed, which also records the run's session in a file, as
    /// `record` says, created now: the run's prompt and reply once it ends,
    /// beside its attach journal, which holds what it showed.
    pub(crate) fn saved_as(
        mut self,
        record: &ExternalRunRecord,
        identity: &RunArtifactIdentity,
        mode: PermissionMode,
    ) -> Box<dyn RunObserver> {
        self.file = ExternalRunFile::create(record, identity, mode);
        Box::new(self)
    }
}

impl RunObserver for ExternalRunFeed {
    fn recorded(&mut self, event: &AttachmentEvent) {
        if let (None, AttachmentEvent::Prompt(prompt)) = (&self.prompt, event) {
            self.prompt = Some(prompt.clone());
        }
        let opening = self.opening.take();
        let events = self.mapped.map(event).into_iter().map(ChildEvent::Session);
        for event in opening.into_iter().chain(events) {
            // The observer went away: nobody follows the run any more.
            let _ = self.events.send(event);
        }
    }

    fn ended(&mut self, reply: Option<&str>) {
        if let Some(file) = self.file.take() {
            file.finish(self.prompt.as_deref().unwrap_or_default(), reply);
        }
    }
}

/// The event channel of a run about to start: both ends when `observer`
/// will hear of the run, neither when nobody follows it.
pub(crate) fn child_events(
    observer: Option<&Arc<dyn ChildObserver>>,
) -> (Option<ChildEventSender>, Option<ChildEvents>) {
    observer.map(|_| mpsc::unbounded_channel()).unzip()
}

/// A subagent run that just started, as its observer follows it.
pub(crate) struct StartedSubagent {
    /// The run's id among its parent session's runs.
    pub(crate) run_id: String,
    /// The session the run shows its events under; `None` for a run on an
    /// external runtime launched without the sender of `events`.
    pub(crate) session: Option<RunSession>,
    /// The directory the run works in.
    pub(crate) workspace: PathBuf,
    /// The run's status, from `queued` until it is terminal.
    pub(crate) status: tokio::sync::watch::Receiver<RunStatus>,
    /// Where the run waits for capacity, while it does.
    pub(crate) queue: QueueWatch,
    /// What the run tells of its session, from its opening; `None` for a
    /// run launched without the sender.
    pub(crate) events: Option<ChildEvents>,
}

/// The session a child run shows its events under, and what it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RunSession {
    /// The session a Rho child writes: its conversation, which a follow-up
    /// continues.
    Rho(rho_sdk::SessionId),
    /// The session a run on an external agent runtime is recorded under.
    /// The runtime keeps its own conversation; the session's file holds the
    /// run's prompt and reply, and the run's attach journal what it showed
    /// (see [`crate::session::SessionEngine::Acp`]).
    External(rho_sdk::SessionId),
}

impl RunSession {
    pub(crate) fn id(&self) -> &rho_sdk::SessionId {
        match self {
            Self::Rho(id) | Self::External(id) => id,
        }
    }
}

impl StartedSubagent {
    /// The run `handle` follows, started as `run_id` in `workspace`, which
    /// sends its session's events to `events`.
    pub(crate) fn of(
        run_id: String,
        workspace: PathBuf,
        handle: &AgentRunHandle,
        events: Option<ChildEvents>,
    ) -> Self {
        Self {
            run_id,
            session: handle.session().cloned(),
            workspace,
            status: handle.clone_status_watch(),
            queue: handle.queue(),
            events,
        }
    }
}

/// A workflow run about to be driven in the background.
pub(crate) struct StartedWorkflow {
    pub(crate) run_id: RunId,
    /// The workspace the run was planned in, where its nodes work.
    pub(crate) workspace: PathBuf,
}

/// How the host follows a workflow run it heard of.
pub(crate) struct HostedWorkflow {
    /// Hears of each of the run's agent node runs.
    pub(crate) observer: Arc<dyn ChildObserver>,
    /// Takes how the run ended. Dropped unsent when the drive stops without
    /// an end, such as when the host's runtime shuts down under it.
    pub(crate) end: tokio::sync::oneshot::Sender<WorkflowEnd>,
}

/// How a workflow run's drive ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WorkflowEnd {
    /// Every node finished and the run succeeded.
    Completed,
    /// The run was cancelled.
    Cancelled,
    /// The run failed, was denied or blocked, or could not be driven.
    Failed(String),
}

#[cfg(test)]
#[path = "subagent_pool_tests.rs"]
mod tests;
