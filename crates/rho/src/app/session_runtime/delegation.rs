//! Background delivery at SDK input boundaries for hosts without an interactive
//! inbox (the daemon and `rho run`). Finished subagents, workflows, and
//! background processes reach the model at the next boundary. Natural
//! completion waits for every undelivered child of the session, whichever
//! prompt started it, and for workflows and process tasks started during
//! this prompt, standing in for the TUI's idle wake, unless the host wakes
//! the idle session (see below). Workflows and tasks from an earlier prompt,
//! such as a `/workflow:<name>` start, only deliver; a later prompt does not
//! wait for them. A process service (`kind: service`, such as a dev server)
//! never holds completion, whichever prompt started it; its exit result
//! still delivers at the next boundary of any prompt. The wait stays inside
//! the original run, so cancellation and the SDK step budget still govern
//! parent continuations.
//! Notices of turns the session started in other sessions through session
//! control (see `app::peer_sessions`) deliver like finished work and never
//! hold completion; only a session whose host starts its turns has them.
//! Hosts that show a transcript take [`Delegation::offered_displays`] to
//! render what the model was given. Children the host runs as its own threads
//! ([`super::ChildAgents::HostThreads`]) are not registered here: they
//! outlive the prompt and report through the host's next prompt instead.
//!
//! Children also outlive a cancelled prompt, so the session keeps their
//! notice binding between prompts with [`Delegation::hold_notices`]. `rho run`
//! drops it with the run.
//!
//! A session whose host runs its children as its own threads (T3 Code) is
//! woken through that host for background work too (see the daemon's
//! `sessions::t3_wake`), so it gets [`BackgroundWait::HostWakes`]: running
//! workflows and process tasks then never hold natural completion, and
//! finished ones still deliver at every boundary. So it is for a session
//! whose host starts a turn of its own when the work finishes, as the daemon
//! does for the TUI ([`BackgroundWait::HostTurns`], `sessions::idle_wake`).
//! There a prompt does not wait for its running subagents either, and a
//! child's informational notices alone buy no provider request: they wait
//! for the next one, in this prompt or a later turn.

use std::time::Instant;

use rho_sdk::{BoundaryInputRequest, InputBoundary, Session, UserInput};
use tokio::sync::mpsc;

use crate::{
    app::{
        boundary_results::BoundaryResults,
        boundary_sources::{any_arrived, BoundarySource, Reserved},
        peer_sessions::PeerInbox,
        pull_requests::PullRequestInbox,
        subagent_manager::SubagentManager,
        subagent_messaging::{NoticePermits, SubagentNotice},
    },
    display_transcript::DisplayTranscript,
    session::SessionPersistence,
    tools::{
        process::ProcessManager, sdk_registry::AppToolSet, ui::SurfaceHost,
        workflow_tracker::WorkflowRunTracker,
    },
};

pub(super) struct Delegation {
    session_id: String,
    requests: mpsc::Receiver<BoundaryInputRequest>,
    subagents: Option<SubagentDelivery>,
    /// The session's work a boundary delivers, in the order the model reads
    /// it: its subagents' results, its workflows', its processes', what the
    /// user did on its A2UI surfaces that no `ui` call waited for, news of
    /// its watched pull requests, and notices of turns it started in other
    /// sessions.
    sources: Vec<BoundarySource>,
    /// Workflows and process tasks started from here on hold natural
    /// completion; older ones, and services, only deliver.
    prompt_started: Instant,
    background_wait: BackgroundWait,
    /// Display rows for each delivery offered to the runtime, when a host asked.
    displays: Option<mpsc::UnboundedSender<(UserInput, DisplayTranscript)>>,
}

/// Whether running workflows and processes hold a prompt's natural completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BackgroundWait {
    /// The prompt waits for the work it started, standing in for an idle wake.
    HoldPrompt,
    /// The host wakes the idle session when the work finishes.
    HostWakes,
    /// The host starts a turn on the idle session when the work finishes,
    /// a subagent included, or a child asks the parent to act. The turn
    /// delivers the result at its first boundary.
    HostTurns,
}

impl BackgroundWait {
    /// How a session whose children `children` runs waits: a host that runs
    /// them as its own threads wakes the session itself, whatever
    /// `idle_turns` says.
    pub(super) fn of(children: super::ChildAgents, idle_turns: super::IdleTurns) -> Self {
        match (children, idle_turns) {
            (super::ChildAgents::HostThreads, _) => Self::HostWakes,
            (super::ChildAgents::InProcess, super::IdleTurns::Host) => Self::HostTurns,
            (super::ChildAgents::InProcess, super::IdleTurns::Never) => Self::HoldPrompt,
        }
    }
}

/// The parent's subagent notice binding for one prompt.
struct SubagentDelivery {
    manager: SubagentManager,
    notices: mpsc::Receiver<SubagentNotice>,
    permits: NoticePermits,
    pending: Vec<SubagentNotice>,
}

/// A notice binding kept between prompts. The binding stays installed, so a
/// child can still queue `message_parent` text or an action request while no
/// prompt runs, and notices a cancelled prompt never delivered reach the next.
pub(super) struct HeldNotices(SubagentDelivery);

/// The background work a prompt delivers and waits for.
pub(super) struct BackgroundSources<'a> {
    pub(super) subagents: Option<&'a SubagentManager>,
    pub(super) processes: Option<&'a ProcessManager>,
    pub(super) workflows: &'a WorkflowRunTracker,
    pub(super) surfaces: Option<&'a SurfaceHost>,
    pub(super) pull_requests: Option<&'a PullRequestInbox>,
    pub(super) peer_sessions: Option<&'a PeerInbox>,
}

impl<'a> BackgroundSources<'a> {
    /// The work of the session's `tools`; a turn adds its host's notices of
    /// the turns it started in other sessions.
    pub(super) fn of(tools: &'a AppToolSet) -> Self {
        Self {
            subagents: tools.subagents(),
            processes: tools.processes(),
            workflows: tools.workflow_tracker(),
            surfaces: tools.surfaces(),
            pull_requests: tools.pull_requests(),
            peer_sessions: None,
        }
    }

    /// Whether work of session `session_id`'s still runs or holds a result
    /// no prompt delivered, whichever prompt started it: a subagent, a
    /// workflow run, a live background process, task or service, or a
    /// finished task's result. A finished service's result does not count:
    /// it waits only for a next prompt, so it must not keep an idle
    /// session loaded or a daemon upgrade waiting. Neither does pull request
    /// news: it is saved, so an unloaded session or a restarted daemon still
    /// delivers it.
    pub(super) fn has_work(&self, session_id: &str) -> bool {
        self.subagents
            .is_some_and(|manager| manager.has_active_or_pending_notification(session_id))
            || self
                .workflows
                .has_active_or_pending_notification(session_id)
            || self
                .processes
                .is_some_and(|processes| processes.has_live() || processes.has_task_result())
            || self.surfaces.is_some_and(SurfaceHost::has_action)
    }
}

impl HeldNotices {
    /// Whether a child's notice waits for the next prompt.
    pub(super) fn has_undelivered(&self) -> bool {
        let Self(delivery) = self;
        !delivery.pending.is_empty() || !delivery.notices.is_empty()
    }
}

impl Delegation {
    /// Installs boundary delivery for one prompt on an idle session. A binding
    /// in `held` resumes the previous prompt's notices; without one the prompt
    /// binds afresh, retiring any earlier binding. `held` is taken only once
    /// attach succeeds, so a failed attach keeps it for the next prompt.
    /// Subagents keep their artifacts in `storage`'s folder when it has one,
    /// and save their sessions as `persistence` says the session does.
    /// Running workflows and processes hold natural completion as `wait`
    /// says.
    pub(super) fn attach(
        session: &Session,
        sources: BackgroundSources<'_>,
        wait: BackgroundWait,
        storage: Option<&crate::session::Session>,
        persistence: SessionPersistence,
        held: &mut Option<HeldNotices>,
    ) -> Result<Self, rho_sdk::Error> {
        let (source, requests) = rho_sdk::boundary_input_channel();
        session.set_boundary_inputs(Some(source))?;
        let session_id = session.id().to_string();
        let mut held = held.take().map(|HeldNotices(delivery)| delivery);
        let subagents = sources.subagents.map(|manager| {
            manager.bind_parent_session(session_id.clone(), storage, persistence);
            held.take().unwrap_or_else(|| {
                let binding = manager.rebind_notices(None);
                SubagentDelivery {
                    manager: manager.clone(),
                    notices: binding.receiver,
                    permits: binding.permits,
                    pending: binding.retained,
                }
            })
        });
        sources.workflows.bind_parent_session(session_id.clone());
        let sources = [
            // Results come from the manager the prompt's notices are bound
            // to, even a binding held over from the last prompt.
            subagents
                .as_ref()
                .map(|delivery| BoundarySource::Subagents {
                    manager: Box::new(delivery.manager.clone()),
                    session: session_id.clone(),
                }),
            Some(BoundarySource::Workflows {
                tracker: sources.workflows.clone(),
                session: session_id.clone(),
            }),
            sources.processes.cloned().map(BoundarySource::Processes),
            sources.surfaces.cloned().map(BoundarySource::Surfaces),
            sources
                .pull_requests
                .cloned()
                .map(BoundarySource::PullRequests),
            sources.peer_sessions.cloned().map(BoundarySource::Peers),
        ]
        .into_iter()
        .flatten()
        .collect();
        Ok(Self {
            session_id,
            requests,
            subagents,
            sources,
            prompt_started: Instant::now(),
            background_wait: wait,
            displays: None,
        })
    }

    /// Display rows for every delivery offered from now on. The host claims
    /// them as the run reports each input applied.
    pub(super) fn offered_displays(&mut self) -> OfferedDisplays {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.displays = Some(sender);
        OfferedDisplays { receiver }
    }

    pub(super) async fn drive<T>(host: &mut Self, run: impl std::future::Future<Output = T>) -> T {
        let service = host.serve();
        tokio::pin!(service);
        let result = tokio::select! {
            biased;
            () = &mut service => unreachable!(),
            result = run => result,
        };
        // The SDK checkpoints input before acknowledging it. Reap any ready
        // acknowledgement before dropping reservations, including when the
        // event pump notices cancellation in that same scheduling turn.
        let _ = futures_util::poll!(&mut service);
        result
    }

    /// Ends this prompt but keeps its notice binding, with every notice not yet
    /// delivered, for the next [`Self::attach`].
    pub(super) fn hold_notices(mut self) -> Option<HeldNotices> {
        self.subagents.take().map(HeldNotices)
    }

    async fn serve(&mut self) {
        while let Some(request) = self.requests.recv().await {
            self.respond(request).await;
        }
        std::future::pending().await
    }

    async fn respond(&mut self, request: BoundaryInputRequest) {
        let boundary = request.boundary();
        let mut notices_open = true;
        let (receipt, mut reservation, notices_offered) = loop {
            // Subscribe before collecting so a finish between the snapshot
            // and the wait below still wakes it.
            let arrived = any_arrived(self.sources.iter().filter_map(|source| match source {
                // The prompt's notice binding waits on its subagents.
                BoundarySource::Subagents { .. } => None,
                BoundarySource::Workflows { .. }
                | BoundarySource::Processes(_)
                | BoundarySource::Surfaces(_)
                | BoundarySource::PullRequests(_)
                | BoundarySource::Peers(_) => Some(source.arrived()),
            }));
            {
                let _delivery = crate::app::notification_delivery::lock();
                let batch = self.collect();
                let due = batch.iter().any(|reserved| !reserved.is_empty())
                    || self.subagents.as_ref().is_some_and(|subagents| {
                        subagents
                            .pending
                            .iter()
                            .any(|notice| notice.delivery.requires_parent_action())
                    })
                    || boundary == InputBoundary::BeforeProvider;
                if due || !self.has_outstanding_work() {
                    // With nothing due, the prompt is about to end. Where the
                    // host starts later turns, notices wait for one of them.
                    let notices_offered = due
                        || match self.background_wait {
                            BackgroundWait::HoldPrompt | BackgroundWait::HostWakes => true,
                            BackgroundWait::HostTurns => false,
                        };
                    let rendered = if notices_offered {
                        self.render(&batch)
                    } else {
                        None
                    };
                    let input = rendered.map(|(model, display)| {
                        let input = UserInput::text(model);
                        if let Some(sink) = &self.displays {
                            // Queued before the reply, so its rows wait for
                            // the applied event. A closed host shows nothing.
                            let _ = sink.send((input.clone(), display));
                        }
                        input
                    });
                    break (request.respond(input), batch, notices_offered);
                }
            }
            match &mut self.subagents {
                Some(subagents) => tokio::select! {
                    notice = subagents.notices.recv(), if notices_open => {
                        if let Some(notice) = notice {
                            subagents.pending.push(notice);
                        } else {
                            notices_open = false;
                        }
                    }
                    () = subagents.manager.wait_for_notification(&self.session_id) => {}
                    () = arrived => {}
                },
                None => arrived.await,
            }
        };
        if receipt.await {
            reservation.iter_mut().for_each(Reserved::commit);
            if notices_offered {
                if let Some(subagents) = &mut self.subagents {
                    for notice in subagents.pending.drain(..) {
                        notice.acknowledge();
                        subagents.permits.release_notice(&notice);
                    }
                }
            }
        }
    }

    /// Drains the subagents' notices, then reserves finished work from every
    /// source, in their order; dropping the reservation uncommitted puts it
    /// back. Call under the delivery lock.
    fn collect(&mut self) -> Vec<Reserved> {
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
        self.sources.iter().map(BoundarySource::reserve).collect()
    }

    /// Model input and display rows for a batch, rendered as the TUI renders them.
    fn render(&self, batch: &[Reserved]) -> Option<(String, DisplayTranscript)> {
        BoundaryResults {
            notices: self
                .subagents
                .as_ref()
                .map(|subagents| subagents.pending.as_slice())
                .unwrap_or_default(),
            reserved: batch,
        }
        .render(self.subagents.as_ref().map(|subagents| &subagents.manager))
        .finish()
    }

    /// Work whose result could still arrive and should hold natural
    /// completion: a finished result no boundary took, a subagent still
    /// running unless the host starts the turn that takes its result, and,
    /// where the prompt waits for its work, a workflow or process task it
    /// started.
    fn has_outstanding_work(&self) -> bool {
        let holds = match self.background_wait {
            BackgroundWait::HoldPrompt => true,
            BackgroundWait::HostWakes | BackgroundWait::HostTurns => false,
        };
        let started = self.prompt_started;
        self.sources.iter().any(|source| match source {
            BoundarySource::Subagents { manager, session } => match self.background_wait {
                BackgroundWait::HoldPrompt | BackgroundWait::HostWakes => {
                    manager.has_active_or_pending_notification(session)
                }
                BackgroundWait::HostTurns => false,
            },
            BoundarySource::Workflows { tracker, session } => {
                tracker.has_pending_notification(session)
                    || (holds && tracker.has_live_started_since(session, started))
            }
            BoundarySource::Processes(processes) => {
                processes.has_pending_notification()
                    || (holds && processes.has_live_task_started_since(started))
            }
            BoundarySource::Surfaces(surfaces) => surfaces.has_action(),
            BoundarySource::PullRequests(inbox) => inbox.has_news(),
            BoundarySource::Peers(inbox) => inbox.has_notices(),
        })
    }
}

/// Display rows for deliveries offered to the runtime. Each waits for the
/// [`rho_sdk::RunEvent::BoundaryInputApplied`] that confirms it, so a host
/// shows a result exactly where it entered the run and never shows one the
/// runtime rejected.
pub(super) struct OfferedDisplays {
    receiver: mpsc::UnboundedReceiver<(UserInput, DisplayTranscript)>,
}

impl OfferedDisplays {
    /// Rows for the `input` a run applied. A rejected offer can only precede
    /// it, so older offers that do not match are discarded.
    pub(super) fn applied(&mut self, input: &UserInput) -> Option<DisplayTranscript> {
        while let Ok((offered, display)) = self.receiver.try_recv() {
            if offered == *input {
                return Some(display);
            }
        }
        None
    }
}

impl Drop for Delegation {
    fn drop(&mut self) {
        let Some(subagents) = &mut self.subagents else {
            return;
        };
        let _delivery = crate::app::notification_delivery::lock();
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
#[path = "delegation_tests.rs"]
mod tests;
