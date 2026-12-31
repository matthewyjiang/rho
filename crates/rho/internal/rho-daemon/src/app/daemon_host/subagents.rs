//! Subagent and workflow runs as child jobs (#1658). Every daemon session's
//! subagents, and the agent nodes of the workflow runs it drives, take
//! capacity from one pool, the daemon-wide budget. Each workflow run is a
//! job whose parent is the job of the session that started it, and each
//! subagent or agent node run is a job whose parent is the job of the
//! session or workflow run that started it.
//!
//! The budget's limit is `behavior.agent_concurrency` in the user's config,
//! applied as soon as the daemon's settings store publishes a change (#1720).
//! A queued run's job reports where it stands in the budget's queue.
//!
//! A run's job follows the run's status: `queued` until the run has
//! capacity, `running`, then `completed`, `failed`, or `cancelled`. A run
//! that gave its slot back while it waited for an answer to its question is
//! `queued` again while it waits for one for its next model request (see
//! `agent_concurrency::RunSlot`). A run stopped because the daemon is
//! stopping ends `interrupted`, as does one the daemon's stop leaves
//! unfinished (see `JobRegistry`).
//!
//! A run also streams its session's events (#1668): the task that follows
//! its status writes them to a stream clients observe by the run's session
//! (see `sessions::child_feeds`), with the job's states and how the run
//! ended. A run on the Rho runtime writes that session; one on Claude Code
//! or Antigravity keeps its runtime's own and is recorded under it.
//!
//! A workflow run's job is `running` while the session drives the run, then
//! takes how the drive ended. A drive the daemon's stop cuts short ends
//! `interrupted`, and the run resumes like one whose process died.

use std::{
    collections::HashMap,
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{AnswerStop, DetachReason, TurnError, TurnErrorKind, TurnOutcome};
use rho_sdk::CancellationToken;
use tokio::sync::{oneshot, watch};

use super::{
    jobs::{
        JobAgent, JobEvent, JobId, JobRecord, JobRegistry, JobState, Moved, RegisterError,
        TransitionError, TurnEnd,
    },
    sessions::{ChildFeeds, ChildStream},
};
use rho_other_agents::subagent::{RunFailure, RunState, RunStatus};
use rho_sessions::{
    app::{
        agent_binding::CapacityClass,
        agent_concurrency::{AgentConcurrency, QueuePlace, QueueWatch, QueuedRun},
        subagent_pool::{
            ChildEvent, ChildEvents, ChildObserver, HostedWorkflow, RunStarter, StartedSubagent,
            StartedWorkflow, SubagentPool, WorkflowEnd,
        },
    },
    config::DEFAULT_AGENT_CONCURRENCY,
};

/// The daemon-wide budget and the jobs of the runs it admits.
pub(super) struct Subagents {
    concurrency: AgentConcurrency,
    jobs: Arc<JobRegistry>,
    queues: Queues,
    /// The event streams of the runs under way.
    feeds: ChildFeeds,
    /// Cancelled once the daemon starts stopping.
    stopping: CancellationToken,
}

/// Where each run waits for capacity, by its job, until the run has it.
type Queues = Arc<Mutex<HashMap<JobId, QueueWatch>>>;

impl Subagents {
    /// No runs yet; their jobs are recorded in `jobs`. The pool starts at
    /// the default limit, which the settings store replaces once it read
    /// the config.
    pub(super) fn new(jobs: Arc<JobRegistry>, stopping: CancellationToken) -> Self {
        Self {
            concurrency: AgentConcurrency::from_config(Some(DEFAULT_AGENT_CONCURRENCY)),
            jobs,
            queues: Queues::default(),
            feeds: ChildFeeds::default(),
            stopping,
        }
    }

    /// The event streams of the runs under way, which a client observes.
    pub(super) fn feeds(&self) -> &ChildFeeds {
        &self.feeds
    }

    /// The daemon-wide budget, whose limit the settings store sets from
    /// `behavior.agent_concurrency` (see `settings`). Runs already going
    /// keep their slots when it shrinks.
    pub(super) fn concurrency(&self) -> AgentConcurrency {
        self.concurrency.clone()
    }

    /// The pool of the session whose turns are job `parent`: the
    /// daemon-wide one, each run recorded as a child job of `parent`.
    pub(super) fn pool_for(&self, parent: JobId) -> SubagentPool {
        SubagentPool::Shared {
            concurrency: self.concurrency.clone(),
            observer: Arc::new(ChildJobs {
                parent,
                jobs: Arc::clone(&self.jobs),
                queues: Arc::clone(&self.queues),
                feeds: self.feeds.clone(),
                stopping: self.stopping.clone(),
            }),
        }
    }

    /// Puts a turn of session job `job`, which another session started, in
    /// line for capacity in the daemon-wide budget, which it shares with
    /// subagent runs (#1714). The job reports where it waits for as long as
    /// the turn's [`TurnBudget::listing`] lives.
    pub(super) fn queue_turn(&self, job: &JobId) -> TurnBudget {
        let line = TurnLine {
            job: job.clone(),
            concurrency: self.concurrency.clone(),
            queues: Arc::clone(&self.queues),
        };
        let (queued, listing) = line.join();
        TurnBudget {
            queued,
            line,
            listing,
        }
    }

    /// Where job `job`'s run waits for capacity, while it does.
    pub(super) fn queue_place(&self, job: &JobId) -> Option<QueuePlace> {
        lock(&self.queues).get(job)?.place()
    }
}

/// A started session's turn in line for the daemon-wide budget.
pub(super) struct TurnBudget {
    pub(super) queued: QueuedRun,
    /// The line, for taking a slot again after lending it (see
    /// `sessions::budget`).
    pub(super) line: TurnLine,
    /// Keeps the job's place in line listed until dropped.
    pub(super) listing: Listing,
}

/// Where the turns of session job `job` get in line for the daemon-wide
/// budget.
#[derive(Clone)]
pub(super) struct TurnLine {
    job: JobId,
    concurrency: AgentConcurrency,
    queues: Queues,
}

impl TurnLine {
    /// A place in line, which the job reports for as long as the listing
    /// lives.
    pub(super) fn join(&self) -> (QueuedRun, Listing) {
        let queued = self.concurrency.join(CapacityClass::Rho);
        lock(&self.queues).insert(self.job.clone(), queued.watch());
        let listing = Listing {
            job: self.job.clone(),
            queues: Arc::clone(&self.queues),
        };
        (queued, listing)
    }

    /// The budget's limit now, `behavior.agent_concurrency`; `None` for no
    /// cap.
    pub(super) fn limit(&self) -> Option<NonZeroUsize> {
        self.concurrency.total_limit()
    }
}

/// A job's place in line, listed for `rho/job/list` until dropped.
pub(super) struct Listing {
    job: JobId,
    queues: Queues,
}

impl Drop for Listing {
    fn drop(&mut self) {
        lock(&self.queues).remove(&self.job);
    }
}

/// A run's `workspace` as the daemon lists it: named as its session's job
/// names the same directory. A run names the directory as its tools
/// resolved it, which on Windows has the verbatim prefix.
fn listed_workspace(workspace: PathBuf) -> PathBuf {
    rho_other_agents::paths::without_verbatim_prefix(workspace)
}

/// Records the runs a session, workflow run or subagent run starts as
/// children of its job: a subagent run's are the children its agent starts
/// on its own.
#[derive(Clone)]
struct ChildJobs {
    parent: JobId,
    jobs: Arc<JobRegistry>,
    queues: Queues,
    feeds: ChildFeeds,
    stopping: CancellationToken,
}

impl ChildJobs {
    /// The same, recording children of job `parent`.
    fn under(&self, parent: JobId) -> Self {
        Self {
            parent,
            ..self.clone()
        }
    }
}

impl ChildObserver for ChildJobs {
    fn workflow_started(&self, run: StartedWorkflow) -> HostedWorkflow {
        let StartedWorkflow { run_id, workspace } = run;
        let workspace = listed_workspace(workspace);
        let (end, ended) = oneshot::channel();
        let record = JobRecord::new_workflow(self.parent.clone(), workspace, run_id);
        let job = record.id.clone();
        if let Err(error) = self.jobs.register(record) {
            unlisted(&error, &self.parent, &run_id.to_string(), "workflow");
            return HostedWorkflow {
                observer: Arc::new(self.clone()),
                end,
            };
        }
        tracing::info!(target: "rho_coding_agent::app::daemon_host::subagents", parent = %self.parent, %job, run = %run_id, "workflow run started");
        tokio::spawn(follow_workflow(
            job.clone(),
            ended,
            Arc::clone(&self.jobs),
            self.stopping.clone(),
        ));
        HostedWorkflow {
            observer: Arc::new(self.under(job)),
            end,
        }
    }

    fn subagent_started(&self, run: StartedSubagent) {
        let StartedSubagent {
            run_id,
            session,
            workspace,
            status,
            queue,
            events,
            task,
            started_by,
        } = run;
        let workspace = listed_workspace(workspace);
        // Set before the run was handed over, as the executor's first status.
        // A run not titled yet shows as its task, from the moment it queues,
        // until `record_title` takes the title it reports.
        let (worktree, agent, title) = {
            let status = status.borrow();
            (
                status.worktree.clone(),
                run_agent(&status),
                status.title.clone().or(task),
            )
        };
        let shown_as = session.as_ref().map(|session| session.id().clone());
        let started = match started_by {
            RunStarter::Rho => JobRecord::new_subagent(
                self.parent.clone(),
                workspace.clone(),
                shown_as,
                run_id.clone(),
                worktree,
            ),
            RunStarter::Runtime => JobRecord::new_runtime_child(
                self.parent.clone(),
                workspace.clone(),
                shown_as,
                run_id.clone(),
            ),
        };
        let record = JobRecord {
            agent,
            title,
            ..started
        };
        let job = record.id.clone();
        // Listed before the job is, so a client that finds the job finds
        // its stream.
        let followed = session.zip(events).map(|(session, events)| Followed {
            events: Some(events),
            stream: self
                .feeds
                .list(session.id().clone(), workspace, &record.state),
            children: self.under(job.clone()),
        });
        if let Err(error) = self.jobs.register(record) {
            unlisted(&error, &self.parent, &run_id, "subagent");
            return;
        }
        tracing::info!(target: "rho_coding_agent::app::daemon_host::subagents", parent = %self.parent, %job, run = %run_id, "subagent run started");
        lock(&self.queues).insert(job.clone(), queue);
        tokio::spawn(record_title(
            job.clone(),
            status.clone(),
            Arc::clone(&self.jobs),
            self.stopping.clone(),
        ));
        tokio::spawn(follow(
            job,
            status,
            followed,
            Arc::clone(&self.jobs),
            Arc::clone(&self.queues),
            self.stopping.clone(),
        ));
    }
}

/// Logs why the `kind` run `run` that job `parent` started goes on with no
/// job of its own. A workflow run's agent nodes are then listed under
/// `parent`.
fn unlisted(error: &RegisterError, parent: &JobId, run: &str, kind: &str) {
    match error {
        RegisterError::Closed => {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::subagents", %parent, run, kind, "daemon stopping; a run started during the stop goes on unlisted");
        }
        RegisterError::Io(error) => {
            tracing::error!(target: "rho_coding_agent::app::daemon_host::subagents", %parent, run, kind, %error, "could not record a run's job; the run goes on unlisted");
        }
    }
}

/// A run whose session's events the daemon streams, and whose agent's own
/// children it lists as the run's.
struct Followed {
    /// What the run's child tells; `None` once the child let go of it.
    events: Option<ChildEvents>,
    stream: ChildStream,
    /// Records the children the run's agent starts on its own as the run
    /// job's.
    children: ChildJobs,
}

impl Followed {
    /// The next thing the run's child tells; never ready once the child
    /// let go.
    async fn next(&mut self) -> ChildEvent {
        loop {
            match &mut self.events {
                Some(events) => match events.recv().await {
                    Some(event) => return event,
                    None => self.events = None,
                },
                None => return std::future::pending().await,
            }
        }
    }

    /// Shows the run's `status` where the stream carries it: its title,
    /// once the stream is open.
    fn show_status(&self, status: &RunStatus) {
        if let Some(title) = &status.title {
            self.stream.titled(title);
        }
    }

    /// Shows what the run's child told, or lists the child its agent
    /// started, with the run's `status` as it
    /// stands: a stream that opens takes the title the run already has.
    fn show(&self, event: ChildEvent, status: &RunStatus) {
        match event {
            ChildEvent::Opened {
                options,
                agent,
                runtime,
                hooks,
            } => {
                self.stream.open(*options, agent, runtime, hooks);
                self.show_status(status);
            }
            ChildEvent::Session(event) => self.stream.publish([event]),
            ChildEvent::RuntimeChild(started) => self.children.subagent_started(*started),
        }
    }

    /// Shows what the child told and this task has not read yet. The child
    /// tells everything before its run's status is terminal.
    fn show_rest(&mut self, status: &RunStatus) {
        while let Some(event) = self
            .events
            .as_mut()
            .and_then(|events| events.try_recv().ok())
        {
            self.show(event, status);
        }
    }
}

/// Records `event` on job `job`, and tells the clients of a `followed` run
/// where it left the job, as `run` stands: a job that ended ends the run's
/// turn, after the rest of its events (see [`ChildStream::record`]).
fn record_and_tell(
    jobs: &JobRegistry,
    job: &JobId,
    event: JobEvent,
    followed: &mut Option<Followed>,
    run: &RunStatus,
) -> Result<Moved, TransitionError> {
    let Some(followed) = followed else {
        return jobs.record(job, event);
    };
    let ended = if let JobEvent::TurnEnded(end) = &event {
        followed.show_rest(run);
        outcome(end, run)
    } else {
        None
    };
    followed.stream.record(|| jobs.record(job, event), ended)
}

/// How the turn of a run that ended as `end`, with status `run`, ended, as
/// its clients are told; `None` for one the daemon's stop interrupted,
/// whose job state says so.
pub(in crate::app::daemon_host) fn outcome(end: &TurnEnd, run: &RunStatus) -> Option<TurnOutcome> {
    match end {
        // A run's status keeps its answer, not why the model stopped.
        TurnEnd::Completed => Some(TurnOutcome::Answered {
            text: run.result.clone().unwrap_or_default(),
            stop: AnswerStop::EndTurn,
        }),
        TurnEnd::Cancelled => Some(TurnOutcome::Cancelled),
        TurnEnd::Failed(message) => Some(TurnOutcome::Failed {
            error: TurnError {
                kind: failure_kind(run.failure),
                message: message.clone(),
            },
        }),
        TurnEnd::Interrupted => None,
        // A run has no time limit of the daemon's.
        TurnEnd::TimedOut { .. } => None,
    }
}

/// What clients are told of a failed run of an external agent's, from what
/// its status says of the failure.
pub(super) fn failure_kind(failure: Option<RunFailure>) -> TurnErrorKind {
    match failure {
        Some(RunFailure::ConversationNotRestored) => TurnErrorKind::ConversationNotRestored,
        Some(RunFailure::SignInRequired) => TurnErrorKind::Authentication,
        Some(RunFailure::Other) | None => TurnErrorKind::Other,
    }
}

/// Records on job `job` the title its run's `status` names, once it does:
/// a follow-up's from the start, as it keeps the title of the run it
/// follows up, and otherwise one generated beside the run, which may land
/// after the run ended. A run is titled at most once. Gives up once the
/// status closes untitled, or the daemon stops.
async fn record_title(
    job: JobId,
    mut status: watch::Receiver<RunStatus>,
    jobs: Arc<JobRegistry>,
    stopping: CancellationToken,
) {
    let titled = tokio::select! {
        titled = status.wait_for(|status| status.title.is_some()) => {
            titled.ok().and_then(|status| status.title.clone())
        }
        () = stopping.cancelled() => None,
    };
    if let Some(title) = titled {
        jobs.set_title(&job, &title);
    }
}

/// Moves job `job` along with its run's `status` until the run ends,
/// streaming the events of a `followed` run to its clients meanwhile.
async fn follow(
    job: JobId,
    mut status: watch::Receiver<RunStatus>,
    mut followed: Option<Followed>,
    jobs: Arc<JobRegistry>,
    queues: Queues,
    stopping: CancellationToken,
) {
    let mut state = JobState::Queued;
    loop {
        let run = status.borrow_and_update().clone();
        if let Some(followed) = &followed {
            followed.show_status(&run);
        }
        if let Some(event) = next_event(&state, &run, stopping.is_cancelled()) {
            match record_and_tell(&jobs, &job, event, &mut followed, &run) {
                Ok(next) => state = next.state,
                // Only the daemon's stop moves a subagent job on besides
                // this task, by recording it interrupted, which no later
                // event of the run undoes.
                Err(error) => {
                    tracing::debug!(target: "rho_coding_agent::app::daemon_host::subagents", %job, %error, "subagent job already ended");
                    break;
                }
            }
        }
        if run.state.is_terminal() {
            break;
        }
        let changed = loop {
            tokio::select! {
                changed = status.changed() => break changed,
                event = next_child_event(&mut followed) => {
                    if let Some(followed) = &followed {
                        followed.show(event, &status.borrow());
                    }
                }
            }
        };
        if changed.is_err() {
            // The executor sends a terminal status before it lets go of
            // the run, even when the run panicked, so only a runtime that
            // shuts down under it gets here.
            let end = if stopping.is_cancelled() {
                TurnEnd::Interrupted
            } else {
                TurnEnd::Failed("the subagent run ended without a status".into())
            };
            if let Err(error) =
                record_and_tell(&jobs, &job, JobEvent::TurnEnded(end), &mut followed, &run)
            {
                tracing::debug!(target: "rho_coding_agent::app::daemon_host::subagents", %job, %error, "subagent job already ended");
            }
            break;
        }
    }
    if let Some(followed) = followed.filter(|_| stopping.is_cancelled()) {
        followed.stream.close(DetachReason::DaemonStopping);
    }
    lock(&queues).remove(&job);
}

/// The next thing a `followed` run's child tells; never ready for a run
/// nobody follows.
async fn next_child_event(followed: &mut Option<Followed>) -> ChildEvent {
    match followed {
        Some(followed) => followed.next().await,
        None => std::future::pending().await,
    }
}

/// Ends workflow job `job` with how its drive `ended`.
async fn follow_workflow(
    job: JobId,
    ended: oneshot::Receiver<WorkflowEnd>,
    jobs: Arc<JobRegistry>,
    stopping: CancellationToken,
) {
    let end = workflow_end(ended.await.ok(), stopping.is_cancelled());
    if let Err(error) = jobs.record(&job, JobEvent::TurnEnded(end)) {
        // Only the daemon's stop, recording it interrupted, ends it first.
        tracing::debug!(target: "rho_coding_agent::app::daemon_host::subagents", %job, %error, "workflow job already ended");
    }
}

/// How a workflow job ends, given how its drive ended, or `None` when the
/// drive stopped without saying: the daemon's runtime shut down under it,
/// which while the daemon is `stopping` is an interruption.
fn workflow_end(ended: Option<WorkflowEnd>, stopping: bool) -> TurnEnd {
    match ended {
        Some(WorkflowEnd::Completed) => TurnEnd::Completed,
        Some(WorkflowEnd::Cancelled) => TurnEnd::Cancelled,
        Some(WorkflowEnd::Failed(error)) => TurnEnd::Failed(error),
        None if stopping => TurnEnd::Interrupted,
        None => TurnEnd::Failed("the workflow run stopped without an end".into()),
    }
}

/// The event that moves a subagent job in `state` to where its `run` is, or
/// `None` when it is there already. A run stopped while the daemon is
/// `stopping` was interrupted, not cancelled.
fn next_event(state: &JobState, run: &RunStatus, stopping: bool) -> Option<JobEvent> {
    match run.state {
        RunState::Queued => match state {
            // Back in line, once a run that gave its slot back wants it again.
            JobState::Running => Some(JobEvent::SlotWanted),
            JobState::Idle
            | JobState::Queued
            | JobState::Requeued
            | JobState::WaitingForInput
            | JobState::Ended(_) => None,
        },
        RunState::Starting | RunState::Running => match state {
            JobState::Queued | JobState::Requeued => Some(JobEvent::Admitted),
            JobState::Idle | JobState::Running | JobState::WaitingForInput | JobState::Ended(_) => {
                None
            }
        },
        RunState::Ok | RunState::Error | RunState::Stopped => run_end(run, stopping)
            .filter(|_| state.in_progress())
            .map(JobEvent::TurnEnded),
    }
}

/// How a run whose status is `run` ended; `None` while it has yet to. A
/// run stopped while the daemon is `stopping` was interrupted, not
/// cancelled.
pub(in crate::app::daemon_host) fn run_end(run: &RunStatus, stopping: bool) -> Option<TurnEnd> {
    match run.state {
        RunState::Queued | RunState::Starting | RunState::Running => None,
        RunState::Ok => Some(TurnEnd::Completed),
        RunState::Error => Some(TurnEnd::Failed(
            run.error
                .clone()
                .unwrap_or_else(|| "the subagent run failed".into()),
        )),
        RunState::Stopped if stopping => Some(TurnEnd::Interrupted),
        RunState::Stopped => Some(TurnEnd::Cancelled),
    }
}

fn lock(queues: &Queues) -> MutexGuard<'_, HashMap<JobId, QueueWatch>> {
    // Entries are only inserted and removed whole.
    queues.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The agent a run's `status` says it runs as, and what runs it. The
/// executor's first status always names both; a retired runtime reads as
/// unknown.
fn run_agent(status: &rho_other_agents::subagent::RunStatus) -> Option<JobAgent> {
    let engine = match status.runtime? {
        rho_other_agents::subagent::RecordedRuntime::Known(runtime) => runtime.into(),
        rho_other_agents::subagent::RecordedRuntime::Retired(_) => {
            rho_protocol::AgentRuntime::Unknown
        }
    };
    Some(JobAgent {
        id: status.agent_id.clone()?,
        engine,
    })
}

#[cfg(test)]
#[path = "subagents_tests.rs"]
mod tests;
