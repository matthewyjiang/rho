//! What the agent of a session a person attends asks them during a turn
//! ([`crate::acp_runtime::person`]), as the session's input requests: a
//! tool approval, a plan approval, or questions, which any client answers
//! with `rho/session/answer` as it would Rho's own. The turn's end
//! withdraws whatever is still open.
//!
//! The agent is only ever answered `allow_once`, so nothing it would keep
//! (Claude writes `allow_always` into its settings) outlives the session.
//! An approval for the session is kept here instead, by the tool call's
//! title, for the session's later turns while the daemon has it loaded.

use std::{collections::HashSet, sync::Arc, time::SystemTime};

use rho_protocol as wire;
use rho_sdk::{ApprovalDecision, HostInputId, ToolCallId};
use tokio::sync::{mpsc, oneshot};

use super::LoadedSession;
use crate::{
    acp_runtime::person::{Asked, PersonAnswer, PersonAsk},
    app::session_runtime::{
        ApprovalId, PlanApprovalId, PlanApprovalRequest, SessionEvent, TurnControl,
    },
    permission::PermissionMode,
};

/// The tool calls a person allowed for the session, by title.
#[derive(Default)]
pub(super) struct AllowedForSession(HashSet<String>);

/// The mode an approved plan carries out: Claude's `allow_once` answer to
/// `ExitPlanMode` moves it to `default`, which asks before each tool.
const PLAN_TARGET: PermissionMode = PermissionMode::Supervised;

/// One turn's asks: what is open, and the answers on their way back.
pub(super) struct TurnAsks {
    /// Names the agent's runtime to whoever answers.
    runtime: String,
    control: mpsc::UnboundedSender<TurnControl>,
    answers: mpsc::UnboundedReceiver<TurnControl>,
    open: Vec<(Key, Waiter)>,
    approvals: u64,
    plans: u64,
    /// The mode a plan the person approved this turn moved the agent to.
    pub(super) left_plan_for: Option<PermissionMode>,
}

/// An open ask, by the id its request carries.
#[derive(PartialEq)]
enum Key {
    Approval(ApprovalId),
    Plan(PlanApprovalId),
    Question(HostInputId),
}

struct Waiter {
    reply: oneshot::Sender<PersonAnswer>,
    /// The title an approval for the session keeps.
    title: Option<String>,
}

impl TurnAsks {
    pub(super) fn new(runtime: &str) -> Self {
        let (control, answers) = mpsc::unbounded_channel();
        Self {
            runtime: runtime.to_owned(),
            control,
            answers,
            open: Vec::new(),
            approvals: 0,
            plans: 0,
            left_plan_for: None,
        }
    }

    /// The next answer a client gave.
    pub(super) async fn answer(&mut self) -> Option<TurnControl> {
        self.answers.recv().await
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
            PersonAsk::Tool { title, .. } if allowed.0.contains(&title) => {
                let _ = reply.send(PersonAnswer::Allow);
            }
            PersonAsk::Tool { tool_call, title } => {
                let id = ApprovalId::nth(self.approvals);
                self.approvals += 1;
                let ask = wire::ApprovalAsk {
                    source: wire::ApprovalSource::ExternalAgent {
                        runtime: self.runtime.clone(),
                    },
                    operation: wire::Operation::AgentTool {
                        title: title.clone(),
                    },
                    reason: "the agent asks before this tool call".to_owned(),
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
                let title = Some(title);
                self.open.push((Key::Approval(id), Waiter { reply, title }));
            }
            PersonAsk::PlanExit { tool_call, plan } => {
                let id = PlanApprovalId::nth(self.plans);
                self.plans += 1;
                let Ok(call_id) = ToolCallId::from_string(tool_call) else {
                    // An agent's id Rho cannot name is no plan to approve.
                    let _ = reply.send(PersonAnswer::Deny);
                    return;
                };
                let request = PlanApprovalRequest {
                    call_id,
                    plan,
                    targets: vec![PLAN_TARGET],
                };
                self.note(
                    session,
                    &SessionEvent::PlanApprovalRequested { id, request },
                    now,
                );
                let title = None;
                self.open.push((Key::Plan(id), Waiter { reply, title }));
            }
            PersonAsk::Form { tool_call, request } => {
                let id = request.id().clone();
                let call_id = tool_call.and_then(|id| ToolCallId::from_string(id).ok());
                let event = SessionEvent::QuestionAsked {
                    id: id.clone(),
                    call_id,
                    request,
                };
                self.note(session, &event, now);
                let title = None;
                self.open.push((Key::Question(id), Waiter { reply, title }));
            }
        }
    }

    fn note(&self, session: &Arc<LoadedSession>, event: &SessionEvent, now: SystemTime) {
        let control = &self.control;
        session
            .change_inputs(|inputs| inputs.note(super::inputs::Asker::Turn, control, event, now));
    }

    /// Hands the agent the person's `answer`, keeping an approval for the
    /// session in `allowed`.
    pub(super) fn answered(&mut self, answer: TurnControl, allowed: &mut AllowedForSession) {
        let (key, answer, keep) = match answer {
            TurnControl::RespondApproval { id, decision } => {
                let (answer, keep) = match decision {
                    ApprovalDecision::AllowOnce => (PersonAnswer::Allow, false),
                    ApprovalDecision::AllowForSession => (PersonAnswer::Allow, true),
                    // Deny, or a decision a newer SDK adds.
                    _ => (PersonAnswer::Deny, false),
                };
                (Key::Approval(id), answer, keep)
            }
            TurnControl::AnswerPlan { id, answer } => {
                let answer = match answer.approved() {
                    Some(mode) => {
                        self.left_plan_for = Some(mode);
                        PersonAnswer::Allow
                    }
                    None => PersonAnswer::Deny,
                };
                (Key::Plan(id), answer, false)
            }
            TurnControl::AnswerQuestion { id, answer } => {
                (Key::Question(id), PersonAnswer::Form(answer), false)
            }
            // Asked of Rho's own loop only.
            TurnControl::AnswerSecret { .. } | TurnControl::HostFailed { .. } => return,
        };
        let Some(at) = self.open.iter().position(|(open, _)| *open == key) else {
            return;
        };
        let (_, Waiter { reply, title }) = self.open.swap_remove(at);
        if let (true, Some(title)) = (keep, title) {
            allowed.0.insert(title);
        }
        // A run that stopped asking takes no answer.
        let _ = reply.send(answer);
    }
}
