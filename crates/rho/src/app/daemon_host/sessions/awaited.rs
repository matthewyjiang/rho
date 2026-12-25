//! The background work a session waits on, whose results the daemon (see
//! `idle_wake`) or the session's host (see `t3_wake`) starts a turn for once
//! they finish while the session is idle.
//!
//! Tasks count; services never do: a background process started as a
//! service neither wakes the session nor keeps it from settling (see
//! `settle`). A session whose prompts hold until their work finishes
//! (`BackgroundWait::HoldPrompt`) waits on nothing between turns.
//!
//! A turn the session started in another session through session control
//! counts too (see `peer_wake`): it runs until it ends, and its notice is a
//! result.

use std::future::Future;

use rho_protocol as wire;

use super::{super::jobs::WorkLeft, background::Sources};
use crate::{
    app::{
        boundary_sources::{any_arrived, BoundarySource},
        lost_processes::LostInbox,
        peer_sessions::PeerInbox,
        pull_requests::PullRequestInbox,
        self_questions::AnswerInbox,
        session_runtime::BackgroundWait,
        subagent_manager::SubagentManager,
        triggers::TriggerInbox,
    },
    tools::{
        process::{LiveProcessSummary, ProcessManager, ProcessRole},
        ui::SurfaceHost,
        workflow_tracker::{WorkflowRailSummary, WorkflowRunTracker},
    },
};

/// Whether a session that waits on `awaited` waits on `item` of its
/// background work between turns, as `rho/session/background/list` says:
/// one with nothing to wait on (see [`AwaitedWork::new`]), whose prompts
/// hold until their work finishes, waits on none of it.
pub(super) fn awaits(awaited: Option<&AwaitedWork>, item: &wire::BackgroundItem) -> Option<bool> {
    awaited.map_or(Some(false), |awaited| awaited.awaits(item))
}

/// The work one session waits on.
#[derive(Clone)]
pub(super) struct AwaitedWork {
    session_id: String,
    processes: Option<ProcessManager>,
    /// The processes an earlier daemon's end took from the session. A lost
    /// task is a result, as its exit would have been; none runs here.
    lost_processes: Option<LostInbox>,
    workflows: WorkflowRunTracker,
    /// The session's subagents, when the daemon's own turns deliver them
    /// (`BackgroundWait::HostTurns`): one that finished, and a child's
    /// request that the parent act, are results.
    subagents: Option<SubagentManager>,
    /// The session's A2UI surfaces, where the daemon starts a turn for what
    /// the user does on one.
    surfaces: Option<SurfaceHost>,
    /// The session's watched pull requests, whose news is a result. A quiet
    /// watch is neither running work nor a result: it never keeps the
    /// session active or loaded.
    pull_requests: Option<PullRequestInbox>,
    /// The runs of triggers that go to the session, which are results. One
    /// that may run later is as quiet as a watch.
    triggers: Option<TriggerInbox>,
    /// Notices of turns the session started in other sessions, which are
    /// results; such a turn still under way is running work.
    peers: Option<PeerInbox>,
    /// Answers to the questions the session asked without waiting, which
    /// are results; an open question is running work.
    answers: Option<AnswerInbox>,
}

impl AwaitedWork {
    /// The work a session that waits as `wait` is woken for, from its
    /// tools' managers; `None` for a session nothing wakes.
    pub(super) fn new(
        wait: BackgroundWait,
        session_id: String,
        workflows: WorkflowRunTracker,
        sources: Sources,
    ) -> Option<Self> {
        let Sources {
            processes,
            lost_processes,
            subagents,
            surfaces,
            pull_requests,
            triggers,
            peers,
            answers,
        } = sources;
        let lost_processes = lost_processes.filter(|_| wait == BackgroundWait::HostTurns);
        let (subagents, surfaces, pull_requests, triggers, peers, answers) = match wait {
            BackgroundWait::HoldPrompt => return None,
            // The host runs the session's children as its own threads and
            // reports them itself, and its client draws no surfaces.
            BackgroundWait::HostWakes => (None, None, None, None, None, None),
            BackgroundWait::HostTurns => {
                (subagents, surfaces, pull_requests, triggers, peers, answers)
            }
        };
        Some(Self {
            session_id,
            processes,
            lost_processes,
            workflows,
            subagents,
            surfaces,
            pull_requests,
            triggers,
            peers,
            answers,
        })
    }

    /// Resolves once a result may have arrived from now on, whatever waits
    /// already. A service's exit, or a child's informational notice,
    /// resolves it too, though neither is a result: callers look again with
    /// [`Self::has_result`].
    pub(super) fn next_result(&self) -> impl Future<Output = ()> {
        // Subscribed here, not at the first poll.
        let sources = [
            self.subagents
                .clone()
                .map(|manager| BoundarySource::Subagents {
                    manager: Box::new(manager),
                    session: self.session_id.clone(),
                }),
            Some(BoundarySource::Workflows {
                tracker: self.workflows.clone(),
                session: self.session_id.clone(),
            }),
            self.processes.clone().map(BoundarySource::Processes),
            self.surfaces.clone().map(BoundarySource::Surfaces),
            self.pull_requests.clone().map(BoundarySource::PullRequests),
            self.triggers.clone().map(BoundarySource::Triggers),
            self.peers.clone().map(BoundarySource::Peers),
            self.answers.clone().map(BoundarySource::Answers),
        ];
        any_arrived(sources.iter().flatten().map(BoundarySource::arrived))
    }

    /// Whether the session watches a pull request or a trigger runs in it on
    /// a schedule, whose news may wake it though nothing else would: a quiet one keeps
    /// it neither active nor loaded.
    pub(super) fn expects_outside_news(&self) -> bool {
        self.pull_requests
            .as_ref()
            .is_some_and(PullRequestInbox::watches)
            || self
                .triggers
                .as_ref()
                .is_some_and(TriggerInbox::expects_runs)
    }

    /// Resolves once pull request news or a trigger's run may have arrived,
    /// which, unlike every other result, need no turn of the session's to
    /// start them.
    pub(super) fn outside_news(&self) -> impl Future<Output = ()> + Send + 'static {
        let sources = [
            self.pull_requests.clone().map(BoundarySource::PullRequests),
            self.triggers.clone().map(BoundarySource::Triggers),
        ];
        any_arrived(sources.iter().flatten().map(BoundarySource::arrived))
    }

    /// Whether a result is waiting or could still arrive. A workflow counts
    /// until its terminal snapshot is published, which follows its last
    /// runtime event; a subagent from its start until a turn takes its
    /// result, under one lock, so one that just finished is never missed.
    pub(super) fn outstanding(&self) -> bool {
        // Live first, results last: a task only goes from live to finished
        // to delivered, so one that finishes between the two looks is still
        // counted by `has_result`.
        self.processes
            .as_ref()
            .is_some_and(ProcessManager::has_live_task)
            || self
                .workflows
                .has_active_or_pending_notification(&self.session_id)
            || self.subagents.as_ref().is_some_and(|subagents| {
                subagents.has_active_or_pending_notification(&self.session_id)
            })
            || self.peers.as_ref().is_some_and(PeerInbox::expecting)
            || self.answers.as_ref().is_some_and(AnswerInbox::expecting)
            || self.has_result()
    }

    /// Whether work that may still give a result runs: the complement, among
    /// the work not yet delivered, of [`Self::has_result`].
    pub(super) fn running(&self) -> bool {
        self.own_running() || self.peers.as_ref().is_some_and(PeerInbox::expecting)
    }

    /// [`Self::running`], but for the turns it started in other sessions:
    /// the work of the session's own.
    fn own_running(&self) -> bool {
        self.processes
            .as_ref()
            .is_some_and(ProcessManager::has_live_task)
            || self.workflows.has_live(&self.session_id)
            || self
                .subagents
                .as_ref()
                .is_some_and(|subagents| subagents.has_running(&self.session_id))
            || self.answers.as_ref().is_some_and(AnswerInbox::expecting)
    }

    /// Whether the session waits on `item` of its background work, as its
    /// clients see it: a task, a workflow run, and a subagent the daemon's
    /// turns deliver, never a service. `None` for work it can't tell: a
    /// process the session's manager no longer has a record of, or a kind
    /// this daemon doesn't know.
    fn awaits(&self, item: &wire::BackgroundItem) -> Option<bool> {
        match item {
            wire::BackgroundItem::Process { id } => {
                self.processes.as_ref()?.role(id).map(ProcessRole::is_task)
            }
            wire::BackgroundItem::Workflow { .. } => Some(true),
            wire::BackgroundItem::Subagent { .. } => Some(self.subagents.is_some()),
            _ => None,
        }
    }

    /// The session's tasks still running or holding a result not yet
    /// delivered, oldest first; never its services.
    pub(super) fn tasks(&self) -> Vec<LiveProcessSummary> {
        self.processes
            .iter()
            .flat_map(ProcessManager::task_summaries)
            .collect()
    }

    /// The session's workflow runs still running or holding a result not
    /// yet delivered, oldest first.
    pub(super) fn workflows(&self) -> Vec<WorkflowRailSummary> {
        self.workflows.rail_summaries(&self.session_id)
    }

    /// Whether a finished result is waiting for the model.
    pub(super) fn has_result(&self) -> bool {
        self.work_finished() || self.has_news() || self.has_word()
    }

    /// Who starts the turn that takes what waits now: another agent when
    /// only what other sessions told this one does, else Rho. A person's
    /// answer given between turns makes the turn theirs whatever this says
    /// (see `jobs/registry_prompted.rs`).
    pub(super) fn wakes_as(&self) -> wire::PromptedBy {
        if self.has_word() && !self.work_finished() && !self.has_news() {
            wire::PromptedBy::Agent
        } else {
            wire::PromptedBy::Rho
        }
    }

    /// What is left of the session's own work: not the turns it started in
    /// other sessions, nor the pull requests it watches, nor triggers.
    pub(super) fn left(&self) -> WorkLeft {
        // Live first, as in `outstanding`.
        if self.own_running() {
            WorkLeft::Running
        } else if self.work_finished()
            || self.answers.as_ref().is_some_and(AnswerInbox::has_answers)
        {
            WorkLeft::Untaken
        } else {
            WorkLeft::Nothing
        }
    }

    /// Whether another session's word waits: a notice of a turn started
    /// there, or an answer to a question of this one's.
    fn has_word(&self) -> bool {
        self.peers.as_ref().is_some_and(PeerInbox::has_notices)
            || self.answers.as_ref().is_some_and(AnswerInbox::has_answers)
    }

    /// Whether news no work of this load's gives waits: of a pull request,
    /// from a trigger, or of a task an earlier daemon lost.
    fn has_news(&self) -> bool {
        self.pull_requests
            .as_ref()
            .is_some_and(PullRequestInbox::has_news)
            || self.triggers.as_ref().is_some_and(TriggerInbox::has_runs)
            || self.lost_processes.as_ref().is_some_and(LostInbox::wakes)
    }

    /// Whether a result of the session's own processes, workflow runs,
    /// subagents or surfaces waits.
    fn work_finished(&self) -> bool {
        self.processes
            .as_ref()
            .is_some_and(ProcessManager::has_task_result)
            || self.workflows.has_pending_notification(&self.session_id)
            || self.subagents.as_ref().is_some_and(|subagents| {
                subagents.has_pending_notification(&self.session_id)
                    || subagents
                        .undelivered_notices(&self.session_id)
                        .iter()
                        .any(|notice| notice.delivery.requires_parent_action())
            })
            || self.surfaces.as_ref().is_some_and(SurfaceHost::has_action)
    }

    /// Resolves once a result is waiting.
    pub(super) async fn result_ready(self) {
        loop {
            // Subscribe before checking so a finish in between still wakes.
            let another = self.next_result();
            if self.has_result() {
                return;
            }
            #[cfg(debug_assertions)]
            if let Some(subagents) = &self.subagents {
                crate::app::quiet_notice_signal::parent_looked(
                    subagents.undelivered_notices(&self.session_id).len(),
                );
            }
            another.await;
        }
    }
}

#[cfg(test)]
#[path = "awaited_tests.rs"]
mod tests;
