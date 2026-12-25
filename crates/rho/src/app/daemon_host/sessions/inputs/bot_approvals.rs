//! What the machine's bot asks of its person ([`wire::Operation::Bot`]),
//! among a session's open requests. The bot's record owns each (see
//! `app::bot`), so these only follow it. They stand apart from what a turn
//! waits on: one may wait for days, and no question queued behind it could
//! time out.

use std::collections::BTreeMap;

use rho_protocol::{self as wire, InputAnswer, InputRequestId, Resolution, RpcError};

use super::{invalid, not_open, resolved, Inputs};
use crate::app::{
    bot::{approval_ask, Ended},
    self_questions::QuestionId,
};

/// A question of the bot, open under a request's id.
pub(super) struct Open {
    question: QuestionId,
    approval: wire::BotApproval,
    /// `approval`, as the request asks it.
    ask: wire::Ask,
}

/// One the person answered.
pub(in super::super) struct Answered {
    pub(in super::super) question: QuestionId,
    pub(in super::super) approval: wire::BotApproval,
    pub(in super::super) ended: Ended,
}

impl Inputs {
    /// Has just `asks` of the bot open: opens those that are new, and
    /// withdraws each other, which it returns.
    pub(in super::super) fn show_bot_approvals(
        &mut self,
        asks: Vec<(QuestionId, wire::BotApproval)>,
    ) -> Vec<wire::BotApproval> {
        let (open, gone) = std::mem::take(&mut self.bot_approvals)
            .into_iter()
            .partition(|(_, open): &(_, Open)| {
                asks.iter().any(|(question, _)| *question == open.question)
            });
        self.bot_approvals = open;
        let gone: BTreeMap<InputRequestId, Open> = gone;
        for id in gone.keys() {
            self.events.push(resolved(*id, Resolution::Withdrawn));
        }
        for (question, approval) in asks {
            let is_open = |open: &Open| open.question == question;
            if self.bot_approvals.values().any(is_open) {
                continue;
            }
            let id = self.next;
            self.next = InputRequestId(id.0 + 1);
            let ask = wire::Ask::Approval(approval_ask(approval.clone()));
            self.events.push(wire::SessionEvent::InputRequested {
                request: Box::new(wire::InputRequest {
                    id,
                    ask: ask.clone(),
                    tool_call: None,
                    timeout: None,
                    asker: wire::InputAsker::Session,
                    subagent: None,
                    told_starter: false,
                    held_by: None,
                }),
            });
            let open = Open {
                question,
                approval,
                ask,
            };
            self.bot_approvals.insert(id, open);
        }
        gone.into_values().map(|open| open.approval).collect()
    }

    pub(in super::super) fn has_bot_approvals(&self) -> bool {
        !self.bot_approvals.is_empty()
    }

    /// Whether request `id` is a question of the bot, which only its person
    /// answers.
    pub(super) fn is_bot_approval(&self, id: InputRequestId) -> bool {
        self.bot_approvals.contains_key(&id)
    }

    /// Takes request `id` out with the person's `answer`, if it is a
    /// question of the bot. The caller settles it before it lets go of the
    /// requests, so that none opens anew meanwhile.
    pub(in super::super) fn answer_bot_approval(
        &mut self,
        id: InputRequestId,
        answer: &InputAnswer,
        fingerprint: Option<&wire::AskFingerprint>,
    ) -> Result<Option<Answered>, RpcError> {
        if !self.is_bot_approval(id) {
            return Ok(None);
        }
        self.check_fingerprint(id, fingerprint)?;
        let ended = match answer {
            InputAnswer::AllowOnce => Ended::Allowed,
            InputAnswer::Deny { .. } => Ended::Refused,
            _ => return Err(invalid("you can only allow this once or deny it")),
        };
        let open = self.bot_approvals.remove(&id).ok_or_else(|| not_open(id))?;
        self.events.push(resolved(id, Resolution::Answered));
        Ok(Some(Answered {
            approval: open.approval,
            question: open.question,
            ended,
        }))
    }

    /// What open request `id` asks.
    pub(super) fn ask(&self, id: InputRequestId) -> Option<&wire::Ask> {
        let of_bot = self.bot_approvals.get(&id).map(|open| &open.ask);
        of_bot.or_else(|| Some(&self.open.get(&id)?.ask))
    }
}
