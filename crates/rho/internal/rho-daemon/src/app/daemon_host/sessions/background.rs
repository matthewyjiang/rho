//! A loaded session's background work: the processes, workflow runs and
//! subagents its turns started that run on their own. Its clients follow it
//! as [`wire::SessionEvent::Background`], list every session's with
//! [`wire::SESSION_BACKGROUND_LIST`], stop one piece with
//! [`wire::SESSION_BACKGROUND_STOP`], and list what ended with
//! [`wire::SESSION_BACKGROUND_ENDED`], which the watcher records (see
//! `background_history`).
//!
//! The work is reported as a turn begins, so a client hears how the work a
//! delivery turn takes ended first; as a turn ends, so it hears what the
//! turn left running first; and by one watcher per loaded session as work
//! starts or ends, turn or no turn. Each report reads the work under the
//! feed's lock, so two reporters never publish out of order. The watcher
//! reports the session's activity with it (see `settle`), since work that
//! starts or ends may change what the session waits on.

use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::CancellationToken;
use tokio::sync::watch;

use super::{
    super::jobs::{TurnEnd, WorkLeft},
    awaited::{self, AwaitedWork},
    background_history::{LoadHistory, Sighting},
    LoadedSession, Sessions,
};
use rho_other_agents::subagent::RunState;
use rho_pull_requests::PullRequestInbox;
use rho_sessions::{
    app::{
        lost_processes::LostKind,
        lost_work::LostInbox,
        peer_sessions::PeerInbox,
        self_questions::AnswerInbox,
        session_runtime::{BackgroundWait, SessionRuntime},
        subagent_manager::{BackgroundChild, SubagentManager},
        triggers::{RunTurn, TriggerInbox},
    },
    blocking::DiskCalls,
    tools::{
        process::{LiveProcessSummary, ProcessManager, ProcessRole, State, STOP_GRACE},
        ui::SurfaceHost,
        workflow_tracker::{WorkflowRailSummary, WorkflowRunTracker},
    },
};
use rho_workflow::{RunLifecycle, WorkflowOutcome};

/// A loaded session's background work, read without its runtime's lock.
pub(super) struct SessionBackground {
    /// The parent id the session's workflow runs and subagents report to.
    session_id: String,
    /// How the session waits for its work, which decides what of it wakes
    /// the idle session.
    wait: BackgroundWait,
    sources: Mutex<Sources>,
    workflows: WorkflowRunTracker,
    /// Counts replacements of the sources, so the watchers that read them
    /// wait on the new ones.
    replaced: watch::Sender<u64>,
    /// Where what started and ended is recorded, once the session is added.
    history: OnceLock<LoadHistory>,
    /// Held over each look at the work and its recording, so no older look
    /// is recorded after a newer one, which would lose what started between.
    recording: Mutex<()>,
    /// Cancelled when the session is dropped, which ends the watcher.
    dropped: CancellationToken,
}

/// The session's tools that run work of their own, when it has them. A
/// reconfigured tool set may replace them.
#[derive(Clone, Default)]
pub(super) struct Sources {
    pub(super) processes: Option<ProcessManager>,
    /// What an earlier daemon's end took from the session, or an idle unload
    /// left untold.
    pub(super) lost_work: Option<LostInbox>,
    pub(super) subagents: Option<SubagentManager>,
    pub(super) surfaces: Option<SurfaceHost>,
    pub(super) pull_requests: Option<PullRequestInbox>,
    pub(super) triggers: Option<TriggerInbox>,
    /// Notices of the turns it started in other sessions (see `peer_wake`).
    pub(super) peers: Option<PeerInbox>,
    /// Answers to the questions it asked without waiting (see
    /// `self_questions`).
    pub(super) answers: Option<AnswerInbox>,
}

impl Sources {
    fn of(runtime: &SessionRuntime) -> Self {
        Self {
            processes: runtime.tools().processes().cloned(),
            lost_work: runtime.lost_work().cloned(),
            subagents: runtime.tools().subagents().cloned(),
            surfaces: runtime.tools().surfaces().cloned(),
            pull_requests: runtime.tools().pull_requests().cloned(),
            triggers: runtime.tools().triggers().cloned(),
            peers: runtime.peer_sessions().cloned(),
            answers: runtime
                .self_questions()
                .map(|questions| questions.answers().clone()),
        }
    }
}

impl SessionBackground {
    /// The background work of the session Rho's loop runs as `runtime`.
    pub(super) fn of(runtime: &SessionRuntime) -> Self {
        Self::of_sources(
            runtime.session_id().to_string(),
            runtime.background_wait(),
            Sources::of(runtime),
            runtime.tools().workflow_tracker().clone(),
        )
    }

    /// The background work of session `session_id`, whatever runs its
    /// turns, which waits for it as `wait`: from `sources`, and the
    /// workflow runs `workflows` tracks. A session an agent of another
    /// runtime runs takes those of the tools it is served (see
    /// `acp_background`).
    pub(super) fn of_sources(
        session_id: String,
        wait: BackgroundWait,
        sources: Sources,
        workflows: WorkflowRunTracker,
    ) -> Self {
        Self {
            session_id,
            wait,
            sources: Mutex::new(sources),
            workflows,
            replaced: watch::Sender::new(0),
            history: OnceLock::new(),
            recording: Mutex::default(),
            dropped: CancellationToken::new(),
        }
    }

    /// Tells the triggers whose runs the session's `turn` read how it ended.
    pub(super) fn tell_triggers(&self, turn: &wire::TurnId, end: &TurnEnd) {
        let Some(triggers) = self.sources().triggers.clone() else {
            return;
        };
        triggers.turn_ended(&match end {
            TurnEnd::Completed | TurnEnd::Cancelled => RunTurn::Done,
            TurnEnd::Failed(_) | TurnEnd::TimedOut { .. } => RunTurn::Failed,
            TurnEnd::Interrupted => RunTurn::CutOff(turn.clone()),
        });
    }

    /// The background work of session `session_id`, which waits for it as
    /// `wait`, from these managers rather than a runtime's tools.
    #[cfg(test)]
    pub(super) fn for_tests(
        session_id: &str,
        wait: BackgroundWait,
        processes: Option<ProcessManager>,
        subagents: Option<SubagentManager>,
    ) -> Self {
        Self::of_sources(
            session_id.to_owned(),
            wait,
            Sources {
                processes,
                subagents,
                ..Sources::default()
            },
            WorkflowRunTracker::new(),
        )
    }

    /// Takes the tools `runtime` has now, as after a configure.
    pub(super) fn refresh(&self, runtime: &SessionRuntime) {
        *self.sources.lock().unwrap_or_else(PoisonError::into_inner) = Sources::of(runtime);
        self.replaced.send_modify(|count| *count += 1);
    }

    /// How the session waits for its work, which decides what of it wakes
    /// the idle session.
    pub(super) fn wait(&self) -> BackgroundWait {
        self.wait
    }

    /// Follows replacements of the sources, as after a configure: one
    /// that follows this call marks the receiver changed.
    pub(super) fn replacements(&self) -> watch::Receiver<u64> {
        self.replaced.subscribe()
    }

    /// The session's A2UI surfaces, when it offers the `ui` tool.
    pub(super) fn surfaces(&self) -> Option<SurfaceHost> {
        self.sources().surfaces
    }

    /// The session's process manager, when its tools have one.
    pub(super) fn processes(&self) -> Option<ProcessManager> {
        self.sources().processes
    }

    /// See [`Sources::lost_work`].
    pub(super) fn lost_work(&self) -> Option<LostInbox> {
        self.sources().lost_work
    }

    /// The workflow runs the session started.
    pub(super) fn workflows(&self) -> &WorkflowRunTracker {
        &self.workflows
    }

    /// The work the daemon or the session's host wakes the idle session
    /// for, from the session's tools now; `None` for a session nothing
    /// wakes, whose prompts hold until their work finishes.
    pub(super) fn awaited(&self) -> Option<AwaitedWork> {
        AwaitedWork::new(
            self.wait,
            self.session_id.clone(),
            self.workflows.clone(),
            self.sources(),
        )
    }

    /// Whether work a turn started runs, also in a session nothing wakes.
    pub(super) fn runs(&self) -> bool {
        self.awaited().is_some_and(|awaited| awaited.running())
            || self
                .processes()
                .is_some_and(|processes| processes.has_live_task())
            || self.workflows.has_live(&self.session_id)
    }

    /// What is left of the session's own work, of what it waits on.
    pub(super) fn left(&self) -> WorkLeft {
        self.awaited()
            .map_or(WorkLeft::Nothing, |awaited| awaited.left())
    }

    /// Ends the session's processes and subagents: those that run as this is
    /// first polled, not what a later turn starts.
    pub(super) async fn end_children(&self) {
        let Sources {
            processes,
            subagents,
            ..
        } = self.sources();
        let processes = async {
            if let Some(processes) = processes {
                processes.shutdown().await;
            }
        };
        let subagents = async {
            if let Some(subagents) = subagents {
                subagents.shutdown().await;
            }
        };
        tokio::join!(processes, subagents);
    }

    fn sources(&self) -> Sources {
        self.sources
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The work as a client sees it: what runs, and what ended whose result
    /// the session's model has yet to be given; processes, then workflow
    /// runs, then subagents, each oldest first.
    fn pending(&self) -> Vec<wire::BackgroundWork> {
        let sources = self.sources();
        let session = self.session_id.as_str();
        let processes = sources
            .processes
            .iter()
            .flat_map(ProcessManager::live_summaries)
            .map(process_work);
        let workflows = self.workflows.rail_summaries(session);
        let workflows = workflows.into_iter().map(workflow_work);
        let subagents = sources
            .subagents
            .iter()
            .flat_map(|subagents| subagents.background(session))
            .map(subagent_work);
        processes.chain(workflows).chain(subagents).collect()
    }

    /// Records what starts and ends from now on in `history`. Call once.
    pub(super) fn follow_in(&self, history: LoadHistory) {
        // A second one would be dropped, and mark nothing: it saw no run.
        let _ = self.history.set(history);
    }

    /// Whether a client asked that the session's results wait for its next
    /// turn, which a later daemon keeps to as well.
    pub(super) fn set_held(&self, held: bool) {
        if let Some(history) = self.history.get() {
            history.set_held(held);
        }
        if let Some(lost) = self.lost_work() {
            lost.set_held(held);
        }
    }

    /// Gives the session's record all its tools keep of their work, so it
    /// notes what started and ended: delivered work too, so an end a poll
    /// took before this look is still recorded. Each piece comes with when
    /// its latest run started, which tells a resumed workflow or a
    /// followed-up subagent from its earlier run under the same id.
    pub(super) fn record(&self) {
        let Some(history) = self.history.get() else {
            return;
        };
        let _recording = self
            .recording
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let sources = self.sources();
        let session = self.session_id.as_str();
        #[cfg(unix)]
        let mut receipts = Vec::new();
        let processes = sources
            .processes
            .iter()
            .flat_map(ProcessManager::kept_summaries)
            .filter(|kept| {
                if kept.helper && !kept.told {
                    #[cfg(unix)]
                    history.track_process(&kept.summary.process_id);
                    return false;
                }
                true
            })
            .map(|kept| {
                #[cfg(unix)]
                if kept.helper {
                    receipts.push(kept.summary.process_id.clone());
                }
                let sighting = Sighting::new(process_work(kept.summary), kept.started)
                    .process_title(kept.title)
                    .stop_asked(kept.stop_asked);
                match (kept.told, kept.role) {
                    (true, _) => sighting,
                    (false, ProcessRole::Task { .. }) => sighting.untold(LostKind::Task),
                    (false, ProcessRole::Service) => sighting.untold(LostKind::Service),
                }
            });
        let workflows = self.workflows.kept_summaries(session).into_iter();
        let workflows = workflows.map(|(started, run, told)| {
            let sighting = Sighting::new(workflow_work(run), started);
            if told {
                sighting
            } else {
                sighting.untold(LostKind::Task)
            }
        });
        let subagents = sources
            .subagents
            .iter()
            .flat_map(|subagents| subagents.kept_children(session))
            .map(|kept| {
                let sighting = Sighting::new(subagent_work(kept.child), kept.started)
                    .stop_asked(kept.stop_asked);
                match kept.told {
                    true => sighting,
                    false => sighting.untold(LostKind::Task),
                }
            });
        let sightings = processes
            .chain(workflows)
            .chain(subagents)
            .collect::<Vec<_>>();
        if history.observe(&sightings) {
            #[cfg(unix)]
            history.retire_processes(&receipts);
        }
    }

    /// Keeps the ends the agent was not told of for its next turn, as the idle
    /// session is about to be unloaded.
    pub(super) fn keep_untold(&self) {
        self.record();
        if let Some(history) = self.history.get() {
            history.keep_untold();
        }
    }

    /// Resolves once a process, subagent or workflow run may have started
    /// or ended, or the agent been told of an end, from now on.
    fn changes(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        // Before reading the sources, so a replacement after the read still
        // resolves it.
        let mut replaced = self.replacements();
        let sources = self.sources();
        // Subscribed here, not at the first poll.
        let exited = sources
            .processes
            .as_ref()
            .map(ProcessManager::notified_owned);
        let started = sources
            .processes
            .as_ref()
            .map(ProcessManager::started_owned);
        let told = sources.processes.as_ref().map(ProcessManager::told_owned);
        let results = sources.subagents.as_ref().map(SubagentManager::told_owned);
        let subagents = sources.subagents.as_ref().map(SubagentManager::changed);
        // A turn it started may stop owing it, which settles it.
        let peers = sources.peers.as_ref().map(PeerInbox::arrived_owned);
        let finished = self.workflows.notified_owned();
        let launched = self.workflows.started_owned();
        let outcomes = self.workflows.told_owned();
        async move {
            let replaced = async move {
                // The sender lives as long as the session.
                let _ = replaced.changed().await;
            };
            tokio::select! {
                () = or_pending(exited) => {}
                () = or_pending(started) => {}
                () = or_pending(told) => {}
                () = or_pending(results) => {}
                () = or_pending(subagents) => {}
                () = or_pending(peers) => {}
                () = finished => {}
                () = launched => {}
                () = outcomes => {}
                () = replaced => {}
            }
        }
    }

    /// Asks `item` to stop. Fails with invalid params for work the session
    /// does not know or that already ended.
    async fn stop(&self, item: &wire::BackgroundItem) -> Result<(), String> {
        let sources = self.sources();
        match item {
            wire::BackgroundItem::Process { id } => {
                let processes = sources.processes.ok_or("the session runs no processes")?;
                processes.stop(id, STOP_GRACE).await
            }
            wire::BackgroundItem::Workflow { run } => {
                let row = self
                    .workflows
                    .rail_summaries(&self.session_id)
                    .into_iter()
                    .find(|row| row.run_id == *run && row.is_live())
                    .ok_or_else(|| format!("no running workflow run '{run}'"))?;
                let run_id = run.parse().map_err(|error| format!("{error}"))?;
                let rho_home =
                    rho_other_agents::paths::rho_dir().map_err(|error| format!("{error:#}"))?;
                rho_sessions::app::session_workflows::cancel::request_cancellation(
                    &rho_home,
                    run_id,
                    row.lifecycle,
                )
                .await
                .map(drop)
                .map_err(|error| error.to_string())
            }
            wire::BackgroundItem::Subagent { run, .. } => sources
                .subagents
                .ok_or("the session runs no subagents")?
                .cancel(&self.session_id, run)
                .map_err(|error| error.to_string()),
            _ => Err("this daemon does not know that kind of work".into()),
        }
    }
}

impl Drop for SessionBackground {
    fn drop(&mut self) {
        self.dropped.cancel();
    }
}

async fn or_pending(future: Option<impl std::future::Future<Output = ()>>) {
    match future {
        Some(future) => future.await,
        None => std::future::pending().await,
    }
}

impl LoadedSession {
    pub(super) fn native_processes(&self) -> Option<ProcessManager> {
        if self.runtime.is_external_cli() {
            return None;
        }
        self.background.processes()
    }

    /// Tells the session's clients its background work, if it changed
    /// since they were last told.
    pub(super) fn report_background(&self) {
        self.feed.update_background(|| self.background.pending());
    }
}

impl Sessions {
    /// Starts `session`'s background watcher, which records in `history`.
    /// Call once, as the session is added.
    pub(super) fn watch_background(&self, session: &Arc<LoadedSession>, history: LoadHistory) {
        session.background.follow_in(history);
        let watcher = watch(Arc::downgrade(session));
        let dropped = session.background.dropped.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = dropped.cancelled() => {}
                () = watcher => {}
            }
        });
    }

    /// `rho/session/background/list`: each loaded session with background
    /// work, by session id, each item saying whether the session waits on
    /// it.
    pub(in crate::app::daemon_host) fn background_list(&self) -> wire::SessionBackgroundListAnswer {
        // Copied out first, so the daemon-wide map is not held while each
        // feed's list is cloned.
        let loaded: Vec<_> = self
            .loaded()
            .iter()
            .map(|(session, loaded)| (session.clone(), Arc::clone(loaded)))
            .collect();
        let mut sessions: Vec<_> = loaded
            .into_iter()
            .map(|(session, loaded)| {
                let awaited = loaded.background.awaited();
                let processes = loaded.background.processes();
                let work = loaded.feed.background().into_iter().map(|work| {
                    let awaits = awaited::awaits(awaited.as_ref(), &work.item);
                    let mut listed = wire::ListedBackgroundWork::new(work, awaits);
                    if let wire::BackgroundItem::Process { id } = &listed.work.item {
                        listed.process_title =
                            processes.as_ref().and_then(|manager| manager.title(id));
                    }
                    listed
                });
                let session = wire::SessionId::new(session.to_string());
                wire::ListedSessionBackground::new(session, work.collect())
            })
            .filter(|listed| !listed.work.is_empty())
            .collect();
        sessions.sort_by(|a, b| a.session.cmp(&b.session));
        wire::SessionBackgroundListAnswer::new(sessions)
    }

    /// `rho/session/background/ended`: the session's ended work, loaded or
    /// not.
    pub(in crate::app::daemon_host) fn background_ended(
        &self,
        params: &wire::SessionBackgroundEndedParams,
    ) -> Result<wire::SessionBackgroundEndedResponse, RpcError> {
        let session = super::reopen::parse_session(&params.session)?;
        Ok(self.background_history.ended(&session))
    }

    /// `rho/session/background/stop`.
    pub(in crate::app::daemon_host) async fn background_stop(
        &self,
        params: wire::SessionBackgroundStopParams,
    ) -> Result<wire::SessionBackgroundStopResponse, RpcError> {
        let session = self.background_session(&params.session).await?;
        session
            .background
            .stop(&params.work)
            .await
            .map_err(|message| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("could not stop background work: {message}"),
                )
            })?;
        Ok(wire::SessionBackgroundStopResponse {})
    }

    /// `rho/session/background/hold`.
    pub(in crate::app::daemon_host) async fn background_hold(
        &self,
        params: wire::SessionBackgroundHoldParams,
    ) -> Result<wire::SessionBackgroundHoldResponse, RpcError> {
        self.background_session(&params.session).await?.hold_wake();
        Ok(wire::SessionBackgroundHoldResponse {})
    }

    /// The loaded `session` whose background work a request is about.
    async fn background_session(
        &self,
        session: &wire::SessionId,
    ) -> Result<Arc<LoadedSession>, RpcError> {
        self.refuse_when_stopping()?;
        self.loaded_session(session).await?.ok_or_else(|| {
            RpcError::new(
                ErrorCode::SessionNotLoaded,
                "the daemon has not loaded the session; attach to it first",
            )
        })
    }
}

/// Reports `session`'s background work each time it may have changed, and
/// records what started and ended, until the session is gone.
/// Holds the session weakly, so it never keeps one loaded.
async fn watch(session: Weak<LoadedSession>) {
    static RECORDS: DiskCalls = DiskCalls::few_at_once();
    loop {
        // Subscribed before the report, so a change in between still wakes
        // the next look.
        let changes = {
            let Some(session) = session.upgrade() else {
                return;
            };
            let changes = session.background.changes();
            session.report_background();
            let recorded = Arc::clone(&session);
            let _ = RECORDS.run(move || recorded.background.record()).await;
            session.report_activity();
            session.jobs.work_moved(&session.job);
            changes
        };
        // A foreground shell only changes what the queue offers. Keep the
        // background subscription alive without rerecording all the work.
        tokio::pin!(changes);
        loop {
            let foreground = {
                let Some(session) = session.upgrade() else {
                    return;
                };
                let changed = session
                    .native_processes()
                    .as_ref()
                    .map(ProcessManager::foreground_changed);
                session.refresh_queue();
                changed
            };
            tokio::select! {
                () = &mut changes => break,
                () = or_pending(foreground) => {}
            }
        }
    }
}

fn process_work(process: LiveProcessSummary) -> wire::BackgroundWork {
    let status = match process.state {
        State::Starting | State::Running => wire::BackgroundStatus::Running,
        State::Exited => wire::BackgroundStatus::Completed,
        State::Terminated => wire::BackgroundStatus::Cancelled,
        State::TimedOut | State::FailedToStart => wire::BackgroundStatus::Failed,
    };
    wire::BackgroundWork {
        item: wire::BackgroundItem::Process {
            id: process.process_id,
        },
        title: process.command,
        status,
        exit_code: process.exit_code,
    }
}

fn workflow_work(run: WorkflowRailSummary) -> wire::BackgroundWork {
    let status = if run.is_live() {
        wire::BackgroundStatus::Running
    } else if run.outcome == Some(WorkflowOutcome::Cancellation) {
        wire::BackgroundStatus::Cancelled
    } else if run.is_failure() || run.lifecycle != RunLifecycle::Completed {
        // A run that stopped short of completing failed, whatever its
        // outcome says.
        wire::BackgroundStatus::Failed
    } else {
        wire::BackgroundStatus::Completed
    };
    wire::BackgroundWork {
        item: wire::BackgroundItem::Workflow { run: run.run_id },
        title: run.workflow_name,
        status,
        exit_code: None,
    }
}

fn subagent_work(child: BackgroundChild) -> wire::BackgroundWork {
    let status = match child.state {
        RunState::Queued | RunState::Starting | RunState::Running => {
            wire::BackgroundStatus::Running
        }
        RunState::Ok => wire::BackgroundStatus::Completed,
        RunState::Error => wire::BackgroundStatus::Failed,
        RunState::Stopped => wire::BackgroundStatus::Cancelled,
    };
    wire::BackgroundWork {
        item: wire::BackgroundItem::Subagent {
            run: child.run,
            session: child
                .session
                .map(|session| wire::SessionId::new(session.to_string())),
        },
        title: child.title,
        status,
        exit_code: None,
    }
}

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;
