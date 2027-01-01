//! The event pump for one turn: SDK run events, approval requests, plan
//! approvals, secret asks, questions for the user, and applied background
//! results, reported to the host in arrival order as [`SessionEvent`]s, with
//! the host's [`TurnControl`] answers routed back to whatever asked.
//!
//! The pump never waits on the host. Requests stay pending until the host
//! answers or the turn withdraws them: a cancel answers open approvals as
//! cancelled and withdraws plan approvals, secret asks, and questions, and the end of the
//! run withdraws its questions, which wait on the user rather than the run.
//!
//! Every run event also feeds the session's compaction follow-up (see
//! [`crate::compaction_metrics`]) before the host sees it.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
};

use futures_util::stream::{FuturesUnordered, StreamExt};
use rho_sdk::{
    hooks::HookDispatcher, ApprovalRequestReceiver, CancellationToken, HostInputId,
    HostInputRefusal, HostInputResponse, PendingApproval, RunEvent, SessionId, UserInput,
};
use tokio::sync::{mpsc, oneshot};

use super::{
    delegation::OfferedDisplays,
    events::{
        cancelled_approval, ApprovalId, PlanApprovalId, PlanApprovalRequest, SecretAskId,
        SessionEvent, TurnControl,
    },
    instructions::InstructionSwitch,
    persist::TurnCheckpoint,
    shown_outputs::CallWatcher,
    turn::TurnIo,
    QuestionSupport,
};
use crate::{
    diagnostics::RuntimeDiagnostics,
    display_transcript::{DisplayTranscript, INSTRUCTIONS_UPDATED},
    tools::{
        plan_exit::{PlanExitDecision, PlanPermissionReceiver, PlanPermissionRequest},
        request_secret::{PendingSecret, SecretOutcome, SecretRequestReceiver},
    },
};

pub(super) enum EventSource<'a> {
    Run(&'a mut rho_sdk::Run),
    #[cfg(test)]
    Channel(&'a mut tokio::sync::mpsc::UnboundedReceiver<RunEvent>),
}

impl EventSource<'_> {
    async fn next(&mut self) -> Option<RunEvent> {
        match self {
            Self::Run(run) => run.next_event().await,
            #[cfg(test)]
            Self::Channel(events) => events.recv().await,
        }
    }

    fn cancel_run(&mut self) {
        match self {
            Self::Run(run) => run.cancel(),
            #[cfg(test)]
            Self::Channel(_) => {}
        }
    }

    /// Answers a host input request. The run acknowledges asynchronously;
    /// nothing waits for it, because a request the run no longer holds
    /// (its tool finished or was cancelled) has nobody left to tell.
    fn answer(&mut self, id: HostInputId, answer: HostInputAnswer) {
        match self {
            Self::Run(run) => {
                let queued = match answer {
                    Ok(response) => run.request_respond(id, response).map(drop),
                    Err(refusal) => run.request_refuse(id, refusal).map(drop),
                };
                if let Err(error) = queued {
                    tracing::warn!(target: "rho_coding_agent::app::session_runtime::pump", %error, "could not answer a host input request");
                }
            }
            #[cfg(test)]
            Self::Channel(_) => {}
        }
    }
}

type HostInputAnswer = Result<HostInputResponse, HostInputRefusal>;

pub(super) enum ApprovalSource<'a> {
    Receiver(Option<&'a mut ApprovalRequestReceiver>),
    #[cfg(test)]
    Channel(&'a mut tokio::sync::mpsc::UnboundedReceiver<PendingApproval>),
}

impl ApprovalSource<'_> {
    async fn next(&mut self) -> Option<PendingApproval> {
        match self {
            Self::Receiver(None) => std::future::pending().await,
            Self::Receiver(Some(receiver)) => receiver.recv().await,
            #[cfg(test)]
            Self::Channel(approvals) => approvals.recv().await,
        }
    }
}

pub(super) struct PumpSources<'a> {
    pub(super) cancel: CancellationToken,
    /// Whether the session's host can put the run's questions to a person.
    pub(super) questions: QuestionSupport,
    pub(super) events: EventSource<'a>,
    pub(super) approvals: ApprovalSource<'a>,
    /// Plan approvals from `exit_plan_mode`; `None` when the session has no
    /// plan handoff.
    pub(super) plan_approvals: Option<&'a mut PlanPermissionReceiver>,
    /// Secret asks from `request_secret`; `None` when the session's
    /// host cannot take them.
    pub(super) secret_asks: Option<&'a mut SecretRequestReceiver>,
    /// Records what the turn's saves write; tests of the event and approval
    /// plumbing pass `None`.
    pub(super) recorder: Option<TurnRecorder<'a>>,
    /// Moves the session to its agent's current instructions once the run
    /// compacted to them; tests of the plumbing pass `None`.
    pub(super) instructions: Option<InstructionSwitch<'a>>,
    /// The session's hooks, told whenever the turn waits for a person, so a
    /// user away from every client can learn of it (#1660). They are told
    /// after the host has the request, so a hook that reacts by attaching a
    /// client finds it open.
    pub(super) hooks: HookDispatcher,
    pub(super) session: &'a SessionId,
    /// The session's diagnostics, whose latest compaction counts what
    /// follows its commit.
    pub(super) diagnostics: &'a RuntimeDiagnostics,
}

/// Records what a turn shows besides its history, so its saves keep it and a
/// reload replays it: the background results handed to the model, each shown
/// where the run applied it, and what finished calls showed that the model
/// did not get.
pub(super) struct TurnRecorder<'a> {
    pub(super) offered: OfferedDisplays,
    pub(super) watcher: CallWatcher,
    pub(super) checkpoint: &'a TurnCheckpoint,
}

impl TurnRecorder<'_> {
    /// Records the rows for an applied boundary input and returns them to
    /// show.
    fn record(&mut self, input: &UserInput) -> Option<DisplayTranscript> {
        let transcript = self.offered.applied(input)?;
        self.checkpoint
            .record_display(input, transcript.display_message());
        Some(transcript)
    }

    /// Records the call `event` finishes, if any.
    fn record_finished(&mut self, event: &RunEvent) {
        if let Some(finished) = self.watcher.finished_by(event) {
            self.checkpoint.record_finished(finished);
        }
    }

    /// Records the scripts the run settled without reporting it.
    fn record_unfinished(&mut self) {
        for settled in self.watcher.unfinished() {
            self.checkpoint.record_finished(settled);
        }
    }
}

/// A plan approval or secret ask the host may still answer. It ends with
/// the answer passed on, or withdrawn when the tool stops waiting first.
type ToolWait = Pin<Box<dyn Future<Output = Settled> + Send>>;

enum Settled {
    Answered,
    PlanWithdrawn(PlanApprovalId),
    SecretWithdrawn(SecretAskId),
}

/// Requests the host has not answered yet.
#[derive(Default)]
struct Pending {
    approvals: BTreeMap<ApprovalId, PendingApproval>,
    plans: BTreeMap<PlanApprovalId, oneshot::Sender<PlanExitDecision>>,
    secrets: BTreeMap<SecretAskId, oneshot::Sender<SecretOutcome>>,
    questions: BTreeSet<HostInputId>,
    next_approval: u64,
    next_plan: u64,
    next_secret: u64,
}

/// Runs the turn's sources until the run's events end and no approval waits
/// on the host. Fails only when the host reports it could not deliver
/// ([`TurnControl::HostFailed`]) or stops answering altogether.
pub(super) async fn pump(sources: PumpSources<'_>, io: &mut TurnIo) -> anyhow::Result<()> {
    let PumpSources {
        cancel,
        questions,
        mut events,
        mut approvals,
        mut plan_approvals,
        mut secret_asks,
        mut recorder,
        mut instructions,
        hooks,
        session,
        diagnostics,
    } = sources;
    let mut cancelled = cancel.is_cancelled();
    let mut events_open = true;
    let mut approvals_open = true;
    let mut received_approval: Option<PendingApproval> = None;
    let mut pending = Pending::default();
    let mut tool_waits: FuturesUnordered<ToolWait> = FuturesUnordered::new();
    loop {
        if !events_open && pending.approvals.is_empty() && tool_waits.is_empty() {
            return Ok(());
        }
        tokio::select! {
            biased;

            () = cancel.cancelled(), if !cancelled => {
                cancelled = true;
                events.cancel_run();
                for (id, mut approval) in std::mem::take(&mut pending.approvals) {
                    let _ = approval.respond(cancelled_approval());
                    io.emit(SessionEvent::ApprovalWithdrawn { id });
                }
                // Dropping a plan's or secret's reply reports its call as
                // cancelled.
                tool_waits.clear();
                for id in std::mem::take(&mut pending.plans).into_keys() {
                    io.emit(SessionEvent::PlanApprovalWithdrawn { id });
                }
                for id in std::mem::take(&mut pending.secrets).into_keys() {
                    io.emit(SessionEvent::SecretWithdrawn { id });
                }
                // The run's cancellation ends the questions themselves.
                withdraw_questions(&mut pending, io);
            }

            event = events.next(), if events_open => {
                let Some(event) = event else {
                    events_open = false;
                    if let Some(recorder) = recorder.as_mut() {
                        recorder.record_unfinished();
                    }
                    withdraw_questions(&mut pending, io);
                    io.emit(SessionEvent::RunClosed);
                    continue;
                };
                if let (RunEvent::BoundaryInputApplied { input, .. }, Some(recorder)) =
                    (&event, recorder.as_mut())
                {
                    if let Some(transcript) = recorder.record(input) {
                        io.emit(SessionEvent::BoundaryApplied { transcript });
                    }
                }
                if let Some(recorder) = recorder.as_mut() {
                    if let RunEvent::SteeringApplied { ids } = &event {
                        recorder.checkpoint.steers_applied(ids);
                    }
                    recorder.record_finished(&event);
                }
                diagnostics.observe_run_event(&event);
                let asked = match &event {
                    RunEvent::HostInputRequested { request } => Some((request.clone(), None)),
                    RunEvent::ToolHostInputRequested { call_id, request } => {
                        Some((request.clone(), Some(call_id.clone())))
                    }
                    _ => None,
                };
                let moved = match (&event, instructions.as_mut()) {
                    (RunEvent::CompactionCompleted { outcome, .. }, Some(instructions)) => outcome
                        .committed_snapshot()
                        .is_some_and(|committed| instructions.compacted(committed.history())),
                    _ => false,
                };
                io.emit(SessionEvent::Run(event));
                if moved {
                    io.emit(SessionEvent::Notice {
                        text: INSTRUCTIONS_UPDATED.to_owned(),
                    });
                }
                if let Some((request, call_id)) = asked {
                    match (questions, cancelled) {
                        (QuestionSupport::Available, false) => {
                            pending.questions.insert(request.id().clone());
                            io.emit(SessionEvent::QuestionAsked {
                                id: request.id().clone(),
                                call_id,
                                request: request.clone(),
                            });
                            hooks.question_requested(session, &request);
                        }
                        // The run's cancellation ends the request.
                        (QuestionSupport::Available, true) => {}
                        // Rho offers no asking tools to such hosts; anything
                        // that asks anyway must not wait forever.
                        (QuestionSupport::Unavailable, _) => {
                            events.answer(request.id().clone(), Err(HostInputRefusal::Declined));
                        }
                    }
                }
            }

            // The SDK queues an attached tool's start before its approval,
            // but both can arrive between the two polls. Go around once
            // more so the host sees the queued start before the request.
            approval = approvals.next(), if events_open && approvals_open && received_approval.is_none() => {
                approvals_open = approval.is_some();
                received_approval = approval;
            }

            Some(mut approval) = async { received_approval.take() }, if received_approval.is_some() => {
                if cancelled {
                    let _ = approval.respond(cancelled_approval());
                    continue;
                }
                let id = ApprovalId(pending.next_approval);
                pending.next_approval += 1;
                io.emit(SessionEvent::ApprovalRequested {
                    id,
                    request: approval.request().clone(),
                });
                hooks.approval_requested(session, approval.request());
                pending.approvals.insert(id, approval);
            }

            request = next_request(plan_approvals.as_deref_mut()), if events_open => {
                let Some(request) = request else {
                    plan_approvals = None;
                    continue;
                };
                if cancelled {
                    // Dropping the reply reports the call as cancelled.
                    continue;
                }
                let id = PlanApprovalId(pending.next_plan);
                pending.next_plan += 1;
                let (answer, answered) = oneshot::channel();
                io.emit(SessionEvent::PlanApprovalRequested {
                    id,
                    request: PlanApprovalRequest {
                        call_id: request.call_id.clone(),
                        plan: request.plan.clone(),
                        targets: request.targets.clone(),
                    },
                });
                hooks.plan_approval_requested(session, &request.plan);
                pending.plans.insert(id, answer);
                tool_waits.push(Box::pin(wait_for_plan(id, request, answered)));
            }

            asked = next_request(secret_asks.as_deref_mut()), if events_open => {
                let Some(PendingSecret { request, reply }) = asked else {
                    secret_asks = None;
                    continue;
                };
                if cancelled {
                    // Dropping the reply reports the call as cancelled.
                    continue;
                }
                let id = SecretAskId(pending.next_secret);
                pending.next_secret += 1;
                let (answer, answered) = oneshot::channel();
                io.emit(SessionEvent::SecretRequested { id, request });
                pending.secrets.insert(id, answer);
                tool_waits.push(Box::pin(wait_for_secret(id, reply, answered)));
            }

            control = io.control.recv() => match control {
                Some(TurnControl::RespondApproval { id, decision }) => {
                    if let Some(mut approval) = pending.approvals.remove(&id) {
                        let _ = approval.respond(decision);
                    }
                }
                Some(TurnControl::AnswerPlan { id, answer }) => {
                    if let Some(reply) = pending.plans.remove(&id) {
                        let _ = reply.send(answer);
                    }
                }
                Some(TurnControl::AnswerSecret { id, outcome }) => {
                    if let Some(reply) = pending.secrets.remove(&id) {
                        let _ = reply.send(outcome);
                    }
                }
                Some(TurnControl::AnswerQuestion { id, answer }) => {
                    if pending.questions.remove(&id) {
                        events.answer(id, answer);
                    }
                }
                Some(TurnControl::HostFailed { message }) => return Err(anyhow::Error::msg(message)),
                // Nothing could answer the requests still pending, or any
                // later one.
                None => anyhow::bail!("the host stopped answering the turn"),
            },

            Some(settled) = tool_waits.next(), if !tool_waits.is_empty() => match settled {
                Settled::Answered => {}
                Settled::PlanWithdrawn(id) => {
                    if pending.plans.remove(&id).is_some() {
                        io.emit(SessionEvent::PlanApprovalWithdrawn { id });
                    }
                }
                Settled::SecretWithdrawn(id) => {
                    if pending.secrets.remove(&id).is_some() {
                        io.emit(SessionEvent::SecretWithdrawn { id });
                    }
                }
            },
        }
    }
}

/// Stops waiting on every open question of the run.
fn withdraw_questions(pending: &mut Pending, io: &TurnIo) {
    for id in std::mem::take(&mut pending.questions) {
        io.emit(SessionEvent::QuestionWithdrawn { id });
    }
}

/// The next request a tool puts to the host, or never without a channel.
async fn next_request<T>(requests: Option<&mut mpsc::UnboundedReceiver<T>>) -> Option<T> {
    match requests {
        Some(requests) => requests.recv().await,
        None => std::future::pending().await,
    }
}

/// Passes the host's answer to a plan approval to the waiting tool.
async fn wait_for_plan(
    id: PlanApprovalId,
    request: PlanPermissionRequest,
    answered: oneshot::Receiver<PlanExitDecision>,
) -> Settled {
    if relay(request.reply, answered).await {
        Settled::Answered
    } else {
        Settled::PlanWithdrawn(id)
    }
}

/// Passes how the host settled a secret ask to the waiting tool.
async fn wait_for_secret(
    id: SecretAskId,
    reply: oneshot::Sender<SecretOutcome>,
    answered: oneshot::Receiver<SecretOutcome>,
) -> Settled {
    if relay(reply, answered).await {
        Settled::Answered
    } else {
        Settled::SecretWithdrawn(id)
    }
}

/// Passes the host's answer on to `reply`, unless the tool stops waiting
/// first or the host drops the request. Whether it passed one on.
async fn relay<T>(mut reply: oneshot::Sender<T>, answered: oneshot::Receiver<T>) -> bool {
    tokio::select! {
        biased;
        () = reply.closed() => false,
        answer = answered => match answer {
            Ok(answer) => {
                let _ = reply.send(answer);
                true
            }
            Err(_) => false,
        },
    }
}

#[cfg(test)]
#[path = "pump_tests.rs"]
mod tests;
