//! What the agent of a session a person attends asks them during a turn
//! ([`rho_other_agents::acp_runtime::person`]), as the session's input requests: a
//! tool approval, a plan approval, or questions, which any client answers
//! with `rho/session/answer` as it would Rho's own. The turn's end
//! withdraws whatever is still open, and the agent withdraws an ask of its
//! own it stops waiting on, as when it aborts the call it asked for.
//!
//! The tools of rho's the turn serves the agent (see `acp_tools.rs`) ask
//! through the same requests, in the same id space: an approval a call
//! needs, and a question a tool asks, whoever opened the session, as a Rho
//! session's do. A call that ends withdraws what it still asks.
//!
//! The agent is only ever answered `allow_once`, so nothing it would keep
//! (Claude writes `allow_always` into its settings) outlives the session.
//! An approval for the session is kept here instead, by what it covers
//! ([`AskedCall::covers`]), such as the tool call's title, for the session's
//! later turns while the daemon has it loaded; a tool call that says nothing
//! to go by is asked about every time.
//!
//! While the agent waits for a person, a budgeted turn may lend its slot
//! (see `budget`), so each answer to an ask of the agent's own takes the
//! slot back for the turn before the agent hears it, as each answer of the
//! served tools does.

use std::{
    collections::HashSet,
    future::poll_fn,
    sync::Arc,
    task::{Context, Poll},
    time::SystemTime,
};

use futures_util::{future::BoxFuture, stream::FuturesUnordered, StreamExt};
use rho_protocol as wire;
use rho_sdk::{ApprovalDecision, HostInputId, HostInputRefusal, HostInputResponse, ToolCallId};
use tokio::sync::{mpsc, oneshot};

use super::{
    acp_tools::{ServedApproval, ServedAsk, ServedQuestion},
    agent_activity::AsksPerson,
    budget::ModelSlot,
    LoadedSession,
};
use rho_other_agents::{
    acp_runtime::person::{Asked, AskedCall, PersonAnswer, PersonAsk},
    permission::PermissionMode,
};
use rho_sessions::{
    app::session_runtime::{
        ApprovalId, PlanApprovalId, PlanApprovalRequest, SessionEvent, TurnControl,
    },
    tools::plan_exit::PlanExitDecision,
};

/// What a person allowed for the session ([`AskedCall::covers`]).
#[derive(Default)]
pub(super) struct AllowedForSession(HashSet<String>);

/// What an approval shows of a tool call the agent gave no title.
const UNTITLED: &str = "a tool call";

/// One turn's asks: what is open, and the answers on their way back.
pub(super) struct TurnAsks {
    /// Names the agent's runtime to whoever answers.
    runtime: String,
    control: mpsc::UnboundedSender<TurnControl>,
    answers: mpsc::UnboundedReceiver<TurnControl>,
    open: OpenAsks,
    /// The session's slot in the agent budget, which the turn may have lent
    /// while the agent waits.
    slot: Arc<ModelSlot>,
    /// The answers to the agent's own asks on their way back, each once the
    /// turn holds its slot again. They go with the turn: a run that ended
    /// takes none.
    going_back: FuturesUnordered<BoxFuture<'static, ()>>,
    /// Counts the agent's approvals and the served tools' alike, so their
    /// ids never collide.
    approvals: u64,
    plans: u64,
}

/// The open asks, by kind and by the id their request carries.
#[derive(Default)]
struct OpenAsks {
    approvals: Vec<(ApprovalId, ApprovalWaiter)>,
    /// The agent's alone: a served tool never asks to leave plan mode.
    plans: Vec<(PlanApprovalId, AgentWaiter)>,
    questions: Vec<(HostInputId, QuestionWaiter)>,
}

/// The agent, waiting for the answer to an ask of its own.
struct AgentWaiter {
    reply: oneshot::Sender<PersonAnswer>,
    /// Counts the agent as waiting on a person.
    waits: AsksPerson,
}

enum ApprovalWaiter {
    /// The agent's own.
    Agent {
        waiter: AgentWaiter,
        /// What an approval for the session keeps ([`AskedCall::covers`]).
        covers: Option<String>,
    },
    /// A served call's.
    Served(Box<ServedApproval>),
}

enum QuestionWaiter {
    /// The agent's own form.
    Agent(AgentWaiter),
    /// A served call's.
    Served(Box<ServedQuestion>),
}

/// A person's answer to an open ask, by the id its request carries: a
/// client's [`TurnControl`] as a turn of an agent's session reads it.
enum Answer {
    Approval(ApprovalId, ApprovalDecision),
    Plan(PlanApprovalId, PlanExitDecision),
    Question(HostInputId, Result<HostInputResponse, HostInputRefusal>),
}

impl Answer {
    /// What `control` answers; none for what only Rho's own loop is sent.
    fn of(control: TurnControl) -> Option<Self> {
        match control {
            TurnControl::RespondApproval { id, decision } => Some(Self::Approval(id, decision)),
            TurnControl::AnswerPlan { id, answer } => Some(Self::Plan(id, answer)),
            TurnControl::AnswerQuestion { id, answer } => Some(Self::Question(id, answer)),
            TurnControl::AnswerSecret { .. } | TurnControl::HostFailed { .. } => None,
        }
    }
}

/// Takes the waiter of `open` whose ask `id` names, if it is still open.
fn take<K: PartialEq, W>(open: &mut Vec<(K, W)>, id: &K) -> Option<W> {
    let at = open.iter().position(|(open, _)| open == id)?;
    Some(open.swap_remove(at).1)
}

impl OpenAsks {
    /// Takes out the next ask of the agent's own whose answer it no longer
    /// waits for, and the event that withdraws it.
    fn poll_withdrawn(&mut self, cx: &mut Context<'_>) -> Poll<SessionEvent> {
        let mut gone = |waiter: &mut AgentWaiter| waiter.reply.poll_closed(cx).is_ready();
        let approval = self
            .approvals
            .iter_mut()
            .position(|(_, waiter)| match waiter {
                ApprovalWaiter::Agent { waiter, .. } => gone(waiter),
                ApprovalWaiter::Served(_) => false,
            });
        if let Some(at) = approval {
            let (id, _) = self.approvals.swap_remove(at);
            return Poll::Ready(SessionEvent::ApprovalWithdrawn { id });
        }
        if let Some(at) = self.plans.iter_mut().position(|(_, waiter)| gone(waiter)) {
            let (id, _) = self.plans.swap_remove(at);
            return Poll::Ready(SessionEvent::PlanApprovalWithdrawn { id });
        }
        let question = self
            .questions
            .iter_mut()
            .position(|(_, waiter)| match waiter {
                QuestionWaiter::Agent(waiter) => gone(waiter),
                QuestionWaiter::Served(_) => false,
            });
        match question {
            Some(at) => {
                let (id, _) = self.questions.swap_remove(at);
                Poll::Ready(SessionEvent::QuestionWithdrawn { id })
            }
            None => Poll::Pending,
        }
    }

    /// Takes out what served call `ended` still asks, and the events that
    /// withdraw it from the session's input requests. Dropping a served
    /// approval denies it, and a dropped question fails the tool's ask, as
    /// the call that asked is gone.
    fn end_call(&mut self, ended: &ToolCallId) -> Vec<SessionEvent> {
        let mut withdrawn = Vec::new();
        self.approvals.retain(|(id, waiter)| {
            let of_call = match waiter {
                ApprovalWaiter::Served(served) => served.call.as_ref() == Some(ended),
                ApprovalWaiter::Agent { .. } => false,
            };
            if of_call {
                withdrawn.push(SessionEvent::ApprovalWithdrawn { id: *id });
            }
            !of_call
        });
        self.questions.retain(|(id, waiter)| {
            let of_call = match waiter {
                QuestionWaiter::Served(served) => served.call == *ended,
                QuestionWaiter::Agent(_) => false,
            };
            if of_call {
                withdrawn.push(SessionEvent::QuestionWithdrawn { id: id.clone() });
            }
            !of_call
        });
        withdrawn
    }
}

impl TurnAsks {
    /// The asks of a turn of the session whose slot in the agent budget is
    /// `slot`, its agent on `runtime`.
    pub(super) fn new(runtime: &str, slot: Arc<ModelSlot>) -> Self {
        let (control, answers) = mpsc::unbounded_channel();
        Self {
            runtime: runtime.to_owned(),
            control,
            answers,
            open: OpenAsks::default(),
            slot,
            going_back: FuturesUnordered::new(),
            approvals: 0,
            plans: 0,
        }
    }

    /// The next answer a client of `session` gave, handing the agent those
    /// on their way back meanwhile, and withdrawing each ask the agent no
    /// longer waits on: it works on, so the turn takes its slot back.
    /// Cancel-safe.
    pub(super) async fn answer(&mut self, session: &Arc<LoadedSession>) -> Option<TurnControl> {
        loop {
            tokio::select! {
                Some(()) = self.going_back.next() => {}
                withdrawn = poll_fn(|cx| self.open.poll_withdrawn(cx)) => {
                    self.note(session, &withdrawn, SystemTime::now());
                    let slot = Arc::clone(&self.slot);
                    self.going_back.push(Box::pin(async move { slot.retake().await }));
                }
                answer = self.answers.recv() => return answer,
            }
        }
    }

    /// The agent waits for a person's answer to its own ask, for its tool
    /// call `tool_call` when it names one, which `reply` takes.
    fn wait(&self, tool_call: Option<String>, reply: oneshot::Sender<PersonAnswer>) -> AgentWaiter {
        AgentWaiter {
            reply,
            waits: self.slot.activity().asks_person(tool_call),
        }
    }

    /// Hands the agent the person's `answer`, once the turn holds its slot
    /// again if it lent it meanwhile. The agent waits no more from now on,
    /// so the turn keeps the slot it takes back.
    fn hand_back(&self, waiter: AgentWaiter, answer: PersonAnswer) {
        let AgentWaiter { reply, waits } = waiter;
        drop(waits);
        let slot = Arc::clone(&self.slot);
        self.going_back.push(Box::pin(async move {
            slot.retake().await;
            // A run that stopped asking takes no answer.
            let _ = reply.send(answer);
        }));
    }

    /// Tells the agent the person approved its `plan`: it leaves plan mode,
    /// and the person hears it did
    /// ([`rho_other_agents::acp_runtime::person::Heard::LeftPlan`]).
    pub(super) fn tell(&self, plan: ApprovedPlan) {
        self.hand_back(plan.waiter, PersonAnswer::Allow);
    }

    /// Opens `asked` as an input request of `session`, or answers it at
    /// once: a tool call the person allowed for the session runs.
    pub(super) fn put(
        &mut self,
        session: &Arc<LoadedSession>,
        asked: Asked,
        allowed: &AllowedForSession,
    ) {
        let Asked { ask, reply } = asked;
        let now = SystemTime::now();
        match ask {
            PersonAsk::Tool {
                asked:
                    AskedCall {
                        covers: Some(covers),
                        ..
                    },
                ..
            } if allowed.0.contains(&covers) => {
                let _ = reply.send(PersonAnswer::Allow);
            }
            PersonAsk::Tool {
                tool_call,
                asked: AskedCall { title, covers },
            } => {
                let id = ApprovalId::nth(self.approvals);
                self.approvals += 1;
                let ask = wire::ApprovalAsk {
                    source: wire::ApprovalSource::ExternalAgent {
                        runtime: self.runtime.clone(),
                    },
                    operation: wire::Operation::AgentTool {
                        title: title.unwrap_or_else(|| UNTITLED.to_owned()),
                    },
                    // The agent gives none; the source and title say it all.
                    reason: String::new(),
                };
                let control = &self.control;
                session.change_inputs(|inputs| {
                    inputs.open_agent_approval(
                        control,
                        id,
                        ask,
                        wire::ToolCallId::new(&tool_call),
                        now,
                    );
                });
                let waiter = self.wait(Some(tool_call), reply);
                self.open
                    .approvals
                    .push((id, ApprovalWaiter::Agent { waiter, covers }));
            }
            PersonAsk::PlanExit {
                tool_call,
                plan,
                to,
            } => {
                let id = PlanApprovalId::nth(self.plans);
                self.plans += 1;
                let Ok(call_id) = ToolCallId::from_string(tool_call.clone()) else {
                    // An agent's id Rho cannot name is no plan to approve.
                    let _ = reply.send(PersonAnswer::Deny);
                    return;
                };
                let request = PlanApprovalRequest {
                    call_id,
                    plan,
                    targets: vec![to],
                };
                self.note(
                    session,
                    &SessionEvent::PlanApprovalRequested { id, request },
                    now,
                );
                let waiter = self.wait(Some(tool_call), reply);
                self.open.plans.push((id, waiter));
            }
            PersonAsk::Form { tool_call, request } => {
                let id = request.id().clone();
                let waiter = self.wait(tool_call.clone(), reply);
                let call_id = tool_call.and_then(|id| ToolCallId::from_string(id).ok());
                let event = SessionEvent::QuestionAsked {
                    id: id.clone(),
                    call_id,
                    request,
                };
                self.note(session, &event, now);
                self.open
                    .questions
                    .push((id, QuestionWaiter::Agent(waiter)));
            }
        }
    }

    /// Opens what `asked`, of a call of a tool the turn serves the agent,
    /// asks as an input request of `session`, or withdraws what a call that
    /// ended still asks.
    pub(super) fn put_served(&mut self, session: &Arc<LoadedSession>, asked: ServedAsk) {
        let now = SystemTime::now();
        match asked {
            ServedAsk::Approval(approval) => {
                let id = ApprovalId::nth(self.approvals);
                self.approvals += 1;
                let request = approval.request().clone();
                let call = request.tool_call_id().cloned();
                self.note(
                    session,
                    &SessionEvent::ApprovalRequested { id, request },
                    now,
                );
                let waiter = ServedApproval { call, approval };
                self.open
                    .approvals
                    .push((id, ApprovalWaiter::Served(Box::new(waiter))));
            }
            ServedAsk::Question { call, input } => {
                let id = input.request().id().clone();
                let event = SessionEvent::QuestionAsked {
                    id: id.clone(),
                    call_id: Some(call.clone()),
                    request: input.request().clone(),
                };
                self.note(session, &event, now);
                let waiter = ServedQuestion { call, input };
                self.open
                    .questions
                    .push((id, QuestionWaiter::Served(Box::new(waiter))));
            }
            ServedAsk::Ended(call) => {
                for withdrawn in self.open.end_call(&call) {
                    self.note(session, &withdrawn, now);
                }
            }
        }
    }

    fn note(&self, session: &Arc<LoadedSession>, event: &SessionEvent, now: SystemTime) {
        let control = &self.control;
        session
            .change_inputs(|inputs| inputs.note(super::inputs::Asker::Turn, control, event, now));
    }

    /// Hands the agent, or the served call that asked, the person's
    /// answer, `control`, keeping an agent's approval for the session in
    /// `allowed`. An answer to an ask no longer open goes nowhere. A plan
    /// the person approved is the caller's to tell the agent of
    /// ([`Self::tell`]), once the turn runs in its mode.
    #[must_use]
    pub(super) fn answered(
        &mut self,
        control: TurnControl,
        allowed: &mut AllowedForSession,
    ) -> Option<ApprovedPlan> {
        let answer = Answer::of(control)?;
        match answer {
            Answer::Approval(id, decision) => match take(&mut self.open.approvals, &id) {
                Some(ApprovalWaiter::Agent { waiter, covers }) => {
                    let (answer, keep) = match decision {
                        ApprovalDecision::AllowOnce => (PersonAnswer::Allow, false),
                        ApprovalDecision::AllowForSession => (PersonAnswer::Allow, true),
                        // Deny, or a decision a newer SDK adds.
                        _ => (PersonAnswer::Deny, false),
                    };
                    if let (true, Some(covers)) = (keep, covers) {
                        allowed.0.insert(covers);
                    }
                    self.hand_back(waiter, answer);
                }
                Some(ApprovalWaiter::Served(served)) => served.answer(decision),
                None => {}
            },
            // The plan's one target: the agent tells whether it left.
            Answer::Plan(id, decision) => {
                let waiter = take(&mut self.open.plans, &id)?;
                match decision.approved() {
                    Some(mode) => return Some(ApprovedPlan { mode, waiter }),
                    None => self.hand_back(waiter, PersonAnswer::Deny),
                }
            }
            Answer::Question(id, answer) => match take(&mut self.open.questions, &id) {
                Some(QuestionWaiter::Agent(waiter)) => {
                    self.hand_back(waiter, PersonAnswer::Form(answer));
                }
                Some(QuestionWaiter::Served(served)) => served.answer(answer),
                None => {}
            },
        }
        None
    }
}

/// A plan the person approved, which the agent has yet to hear of.
pub(super) struct ApprovedPlan {
    mode: PermissionMode,
    waiter: AgentWaiter,
}

impl ApprovedPlan {
    /// The mode the plan is carried out in.
    pub(super) fn mode(&self) -> PermissionMode {
        self.mode
    }
}

#[cfg(test)]
#[path = "acp_asks_tests.rs"]
mod tests;
