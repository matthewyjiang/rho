//! A session's finished background work, delivered to its model as one
//! [`Batch`]: collected under the delivery lock (`notification_delivery`),
//! rendered once for the model and the transcript ([`BoundaryResults`]),
//! and committed only once the model took it. A batch dropped uncommitted
//! puts its results back, so a delivery the model never took loses nothing.
//!
//! Rho's own boundaries (`session_runtime::delegation`) and the turns of a
//! daemon session an agent on another runtime runs
//! (`daemon_host::sessions::acp_background`) share these mechanics. When a
//! batch is due, and what holds a prompt open, stays each host's policy.

use std::time::Instant;

use tokio::sync::mpsc;

use crate::{
    app::{
        boundary_results::BoundaryResults,
        boundary_sources::{any_arrived, Arrival, BoundarySource, Reserved},
        lost_work::{LostInbox, ReadEnds},
        notification_delivery::{self, DeliveryLock},
        peer_sessions::PeerInbox,
        result_delivery::SavedResults,
        self_questions::AnswerInbox,
        session_runtime::BackgroundWait,
        subagent_manager::SubagentManager,
        subagent_messaging::{NoticePermits, SubagentNotice},
        triggers::{RunBatch, TriggerInbox},
    },
    display_transcript::DisplayTranscript,
    tools::{
        process::ProcessManager, sdk_registry::AppToolSet, ui::SurfaceHost,
        workflow_tracker::WorkflowRunTracker,
    },
};
use rho_pull_requests::PullRequestInbox;

/// The background work a session delivers.
pub struct BackgroundSources<'a> {
    pub subagents: Option<&'a SubagentManager>,
    pub processes: Option<&'a ProcessManager>,
    /// What an earlier daemon's end took from the session, or an idle unload
    /// left untold.
    pub lost_work: Option<&'a LostInbox>,
    pub workflows: &'a WorkflowRunTracker,
    pub surfaces: Option<&'a SurfaceHost>,
    pub pull_requests: Option<&'a PullRequestInbox>,
    pub triggers: Option<&'a TriggerInbox>,
    pub peer_sessions: Option<&'a PeerInbox>,
    pub answers: Option<&'a AnswerInbox>,
}

impl<'a> BackgroundSources<'a> {
    /// Where the agent reads how its work ended.
    pub(crate) fn read_ends(&self) -> ReadEnds {
        ReadEnds {
            processes: self.processes.cloned(),
            subagents: self.subagents.cloned(),
            workflows: Some(self.workflows.clone()),
            lost: self.lost_work.cloned(),
            triggers: self.triggers.cloned(),
        }
    }

    /// The work of the session's `tools`; a turn adds its host's notices of
    /// the turns it started in other sessions, and the work an earlier
    /// daemon lost.
    pub fn of(tools: &'a AppToolSet) -> Self {
        Self {
            subagents: tools.subagents(),
            processes: tools.processes(),
            lost_work: None,
            workflows: tools.workflow_tracker(),
            surfaces: tools.surfaces(),
            pull_requests: tools.pull_requests(),
            triggers: tools.triggers(),
            peer_sessions: None,
            answers: None,
        }
    }

    /// Whether work of session `session_id`'s still runs or holds a result
    /// no prompt delivered, whichever prompt started it: a subagent, a
    /// workflow run, a live background process, task or service, or a
    /// finished task's result. A finished service's result does not count:
    /// it waits only for a next prompt, so it must not keep an idle
    /// session loaded or a daemon upgrade waiting. Neither do pull
    /// request news, triggers' runs and lost work: they are saved, so
    /// an unloaded session or a restarted daemon still delivers them.
    pub(crate) fn has_work(&self, session_id: &str) -> bool {
        self.has_unmovable_work(session_id)
            || self
                .processes
                .is_some_and(|processes| processes.has_live() || processes.has_task_result())
    }

    /// Of [`Self::has_work`], what ends with the engine that runs the
    /// session: all but the processes a helper runs, which the session's
    /// next engine connects to.
    fn has_unmovable_work(&self, session_id: &str) -> bool {
        self.subagents
            .is_some_and(|manager| manager.has_active_or_pending_notification(session_id))
            || self
                .workflows
                .has_active_or_pending_notification(session_id)
            || self.processes.is_some_and(ProcessManager::has_unmovable)
            || self.surfaces.is_some_and(SurfaceHost::has_action)
    }

    /// Whether work of session `session_id`'s still runs: a live background
    /// process, task or service, or a subagent or workflow run that has not
    /// finished. A subagent that waits on a person's answer to its question
    /// still runs. Unlike [`Self::has_work`], no result counts: not a
    /// finished task's, child's or workflow run's, nor a surface action.
    ///
    /// For a host with no waker of its idle sessions, as for a daemon
    /// session an agent of another runtime runs whose client takes no turns
    /// the daemon starts: a result there waits for a turn nothing will
    /// start, so counting it would keep the session loaded, and a daemon
    /// upgrade waiting, forever. A task's or subagent's result waits out an
    /// unload (see `app::lost_work`); a workflow run's, or an action, is lost
    /// with it. A session the daemon wakes takes [`Self::has_work`] instead.
    pub(crate) fn has_live_work(&self, session_id: &str) -> bool {
        self.subagents
            .is_some_and(|manager| manager.has_running(session_id))
            || self.workflows.has_live(session_id)
            || self.processes.is_some_and(ProcessManager::has_live)
    }
}

/// What of a session's background work keeps it loaded and a daemon
/// upgrade waiting, as its host says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CountedWork {
    /// What still runs, or holds a result or a child's notice no prompt
    /// took: something may still deliver that result before a teardown.
    Results,
    /// Only what still runs ([`BackgroundSources::has_live_work`]): nothing
    /// will deliver a result, as for a session no waker wakes, or one whose
    /// waker gave up on the result it holds.
    Live,
    /// Of [`Self::Results`], what another engine of the session could not
    /// take over: all but the processes a helper runs.
    Unmovable,
}

/// Whether work of session `session_id` from `sources`, or a child's
/// notice `held` keeps for the next prompt, is work a teardown would stop
/// or drop, counted as `counted` says.
pub fn has_work(
    session_id: &str,
    sources: &BackgroundSources<'_>,
    held: Option<&HeldNotices>,
    counted: CountedWork,
) -> bool {
    match counted {
        CountedWork::Results => {
            sources.has_work(session_id) || held.is_some_and(HeldNotices::has_undelivered)
        }
        CountedWork::Live => sources.has_live_work(session_id),
        CountedWork::Unmovable => {
            sources.has_unmovable_work(session_id) || held.is_some_and(HeldNotices::has_undelivered)
        }
    }
}

/// The session's subagent notice binding: what its children told it before
/// they finished (`message_parent`, action requests).
struct NoticeBinding {
    manager: SubagentManager,
    notices: mpsc::Receiver<SubagentNotice>,
    permits: NoticePermits,
    /// Notices received and not yet delivered, in send order.
    pending: Vec<SubagentNotice>,
    /// Whether `notices` may still bring one.
    open: bool,
}

/// A notice binding kept between prompts. The binding stays installed, so a
/// child can still queue `message_parent` text or an action request while no
/// prompt runs, and notices a cancelled prompt never delivered reach the next.
pub struct HeldNotices(NoticeBinding);

impl HeldNotices {
    /// Whether a child's notice waits for the next prompt.
    pub(crate) fn has_undelivered(&self) -> bool {
        let Self(binding) = self;
        !binding.pending.is_empty() || !binding.notices.is_empty()
    }
}

/// Finished work a delivery reserved from its sources, in their order.
/// Dropping it uncommitted puts it back.
pub struct Batch(Vec<Reserved>);

impl Batch {
    /// Whether a source gave it a result.
    pub fn has_results(&self) -> bool {
        let Self(reserved) = self;
        reserved.iter().any(|reserved| !reserved.is_empty())
    }

    /// Whether it holds a trigger's run, whose prompt is a task.
    pub fn has_runs(&self) -> bool {
        let Self(reserved) = self;
        reserved
            .iter()
            .any(|reserved| matches!(reserved, Reserved::Triggers(..)) && !reserved.is_empty())
    }

    /// It goes to a run that acts on it before its host commits it (see
    /// [`Reserved::offered`]): an SDK run, which goes on without the
    /// input only for a steer, and is then offered it again first. Not for a host whose run may go on without having
    /// read it, as an ACP agent's held message does, which counts from its
    /// commit alone.
    pub(crate) fn offered(&self) {
        let Self(reserved) = self;
        reserved.iter().for_each(Reserved::offered);
        for source in reserved {
            if let Reserved::Peers(inbox, batch) = source {
                let mixed = reserved
                    .iter()
                    .any(|other| !matches!(other, Reserved::Peers(..)) && !other.is_empty());
                inbox.offer_handoff(if mixed { &[] } else { &batch.notices });
            }
        }
    }

    /// Whether each source gave it a result, in their order.
    #[cfg(test)]
    pub(crate) fn results_by_source(&self) -> Vec<bool> {
        let Self(reserved) = self;
        reserved
            .iter()
            .map(|reserved| !reserved.is_empty())
            .collect()
    }
}

/// Whether a delivery gave the model the children's pending notices too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notices {
    /// They went with it: committing it acknowledges them.
    Offered,
    /// They wait for a later delivery.
    Kept,
}

/// Delivery of one session's background work, from its sources, for as
/// long as one prompt (or one agent's turn) runs. Dropping it retires the
/// children's notice binding; [`Self::hold`] keeps it for the next.
pub struct BackgroundDelivery {
    session_id: String,
    subagents: Option<NoticeBinding>,
    /// The work a delivery takes, in the order the model reads it: the
    /// subagents' results, the workflows', the processes', what the user
    /// did on A2UI surfaces that no `ui` call waited for, news of watched
    /// pull requests, triggers' runs, and notices of turns the session started in other
    /// sessions.
    sources: Vec<BoundarySource>,
    read_ends: ReadEnds,
}

impl BackgroundDelivery {
    /// Delivers session `session_id`'s work from `sources`. A binding in
    /// `held` resumes the last prompt's children's notices; without one the
    /// delivery binds afresh, retiring any earlier binding. The session's
    /// workflow runs report to it from now on.
    pub fn bind(
        session_id: String,
        sources: BackgroundSources<'_>,
        held: Option<HeldNotices>,
    ) -> Self {
        let mut held = held.map(|HeldNotices(binding)| binding);
        let subagents = sources.subagents.map(|manager| {
            held.take().unwrap_or_else(|| {
                let binding = manager.rebind_notices(None);
                NoticeBinding {
                    manager: manager.clone(),
                    notices: binding.receiver,
                    permits: binding.permits,
                    pending: binding.retained,
                    open: true,
                }
            })
        });
        sources.workflows.bind_parent_session(session_id.clone());
        let read_ends = sources.read_ends();
        let sources = [
            // Results come from the manager the notices are bound to, even a
            // binding held over from the last prompt.
            subagents.as_ref().map(|binding| BoundarySource::Subagents {
                manager: Box::new(binding.manager.clone()),
                session: session_id.clone(),
            }),
            Some(BoundarySource::Workflows {
                tracker: sources.workflows.clone(),
                session: session_id.clone(),
            }),
            sources.processes.cloned().map(BoundarySource::Processes),
            sources.lost_work.cloned().map(BoundarySource::LostWork),
            sources.surfaces.cloned().map(BoundarySource::Surfaces),
            sources
                .pull_requests
                .cloned()
                .map(BoundarySource::PullRequests),
            sources.triggers.cloned().map(BoundarySource::Triggers),
            sources.peer_sessions.cloned().map(BoundarySource::Peers),
            sources.answers.cloned().map(BoundarySource::Answers),
        ]
        .into_iter()
        .flatten()
        .collect();
        Self {
            session_id,
            subagents,
            sources,
            read_ends,
        }
    }

    /// The conversation was saved with all that was delivered so far.
    pub fn conversation_saved(&self) {
        self.read_ends.conversation_saved(SavedResults::All);
    }

    /// The agent keeps the conversation itself, and has the triggers' runs
    /// delivered so far.
    pub fn agent_has_runs(&self) {
        if let Some(triggers) = &self.read_ends.triggers {
            triggers.conversation_saved();
        }
    }

    /// Ends the delivery but keeps its notice binding, with every notice not
    /// yet delivered, for the next [`Self::bind`].
    pub fn hold(mut self) -> Option<HeldNotices> {
        self.subagents.take().map(HeldNotices)
    }

    /// The sources a delivery takes from, for a host's policy on what is
    /// due and what holds a prompt open.
    pub(crate) fn sources(&self) -> &[BoundarySource] {
        &self.sources
    }

    /// Tells whether the work a run started since `started`, or a result
    /// nobody took, still holds the run open
    /// ([`BoundarySource::outstanding`]).
    pub(crate) fn holds_run(&self, started: Instant) -> impl Fn() -> bool + Send + Sync + 'static {
        let sources = self.sources.clone();
        move || {
            // Results are published under it, so work that ends meanwhile is
            // still live or its result is there: never neither.
            let _delivery = notification_delivery::lock();
            sources
                .iter()
                .any(|source| source.outstanding(BackgroundWait::HoldPrompt, started))
        }
    }

    /// Resolves once a result of any source but the subagents may have
    /// arrived from now on, subscribed when called: the children reach
    /// [`Self::changed`] through the notice binding. Subscribe before
    /// [`Self::collect`], so a finish in between still wakes the wait.
    pub fn arrivals(&self) -> Arrival {
        any_arrived(self.sources.iter().filter_map(|source| match source {
            BoundarySource::Subagents { .. } => None,
            BoundarySource::Workflows { .. }
            | BoundarySource::Processes(_)
            | BoundarySource::LostWork(_)
            | BoundarySource::Surfaces(_)
            | BoundarySource::PullRequests(_)
            | BoundarySource::Triggers(_)
            | BoundarySource::Peers(_)
            | BoundarySource::Answers(_) => Some(source.arrived()),
        }))
    }

    /// Resolves once `arrived`, from [`Self::arrivals`], does, a child ends,
    /// or a child's notice arrives, which it keeps for the next delivery.
    pub async fn changed(&mut self, arrived: Arrival) {
        match &mut self.subagents {
            Some(subagents) => tokio::select! {
                notice = subagents.notices.recv(), if subagents.open => match notice {
                    Some(notice) => subagents.pending.push(notice),
                    None => subagents.open = false,
                },
                () = subagents.manager.wait_for_notification(&self.session_id) => {}
                () = arrived => {}
            },
            None => arrived.await,
        }
    }

    /// Takes the triggers' runs for [`Self::collect`]. Waits for the disk, so
    /// call it before the delivery lock, which every session needs.
    pub fn take_runs(&self) -> RunBatch {
        let triggers = self.read_ends.triggers.as_ref();
        triggers.map(TriggerInbox::take).unwrap_or_default()
    }

    /// Whether a source has a result. Takes no run, which would be saved.
    pub(crate) fn has_results(&mut self) -> bool {
        let triggers = self.read_ends.triggers.as_ref();
        triggers.is_some_and(TriggerInbox::has_runs)
            || self
                .collect(RunBatch::default(), &notification_delivery::lock())
                .has_results()
    }

    /// Drains the children's notices, then reserves finished work from every
    /// source, under the delivery lock `_delivery` holds, with the `runs` of
    /// [`Self::take_runs`].
    pub fn collect(&mut self, mut runs: RunBatch, _delivery: &DeliveryLock) -> Batch {
        if let Some(subagents) = &mut self.subagents {
            while let Ok(notice) = subagents.notices.try_recv() {
                subagents.pending.push(notice);
            }
            let permits = &subagents.permits;
            subagents.pending.retain(|notice| {
                if notice.is_acknowledged() {
                    permits.release_notice(notice);
                    false
                } else {
                    true
                }
            });
        }
        let sources = self.sources.iter();
        Batch(sources.map(|source| source.reserve(&mut runs)).collect())
    }

    /// Whether a child's notice waits for delivery.
    pub fn has_notices(&self) -> bool {
        self.subagents
            .as_ref()
            .is_some_and(|subagents| !subagents.pending.is_empty())
    }

    /// Whether a child's notice that waits asks the parent to act.
    pub fn action_requested(&self) -> bool {
        self.subagents.as_ref().is_some_and(|subagents| {
            subagents
                .pending
                .iter()
                .any(|notice| notice.delivery.requires_parent_action())
        })
    }

    /// Model input and display rows for `batch` and the notices that wait,
    /// rendered as the TUI renders them; `None` when there is nothing.
    pub fn render(&self, batch: &Batch) -> Option<(String, DisplayTranscript)> {
        let Batch(batch) = batch;
        BoundaryResults {
            notices: self
                .subagents
                .as_ref()
                .map(|subagents| subagents.pending.as_slice())
                .unwrap_or_default(),
            reserved: batch.as_slice(),
        }
        .render(self.subagents.as_ref().map(|subagents| &subagents.manager))
        .finish()
    }

    /// The model took `batch`, and the notices that wait as `notices` says:
    /// they are delivered.
    pub fn commit(&mut self, batch: Batch, notices: Notices) {
        let Batch(mut batch) = batch;
        batch.iter_mut().for_each(Reserved::commit);
        if let (Notices::Offered, Some(subagents)) = (notices, &mut self.subagents) {
            for notice in subagents.pending.drain(..) {
                notice.acknowledge();
                subagents.permits.release_notice(&notice);
            }
        }
    }
}

impl Drop for BackgroundDelivery {
    fn drop(&mut self) {
        let Some(subagents) = &mut self.subagents else {
            return;
        };
        let _delivery = notification_delivery::lock();
        subagents.manager.unbind_notices();
        // Cancellation can leave queued notices behind. A host that drops the
        // binding instead of holding it retires their receipts with it.
        while let Ok(notice) = subagents.notices.try_recv() {
            subagents.pending.push(notice);
        }
        for notice in subagents.pending.drain(..) {
            subagents.permits.release_notice(&notice);
        }
    }
}

#[cfg(test)]
#[path = "background_delivery_tests.rs"]
mod tests;
