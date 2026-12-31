//! A delegated run's approvals are session inputs, not the current turn's.

use std::time::SystemTime;

use rho_protocol::{self as wire, Resolution};
use rho_sdk::ApprovalRequest;
use rho_sessions::app::{
    session_runtime::{cancelled_approval, ApprovalId, TurnControl},
    subagent_host_input::ChildAsker,
};
use tokio::sync::mpsc;

use super::{asks, resolved, wire_tool_call, Asker, Inputs, Waiting};

impl Inputs {
    pub(in super::super) fn open_child_approval(
        &mut self,
        control: &mpsc::UnboundedSender<TurnControl>,
        id: ApprovalId,
        asker: &ChildAsker,
        request: &ApprovalRequest,
    ) {
        let mut ask = asks::approval(request);
        let scope = format!(
            "Subagent {}: a session approval applies only to this run.",
            asker.label()
        );
        ask.reason = match ask.reason.as_str() {
            "" => scope,
            reason => format!("{scope} {reason}"),
        };
        self.open(
            Asker::Subagent(asker.wire()),
            control,
            Waiting::Approval(id),
            wire::Ask::Approval(ask),
            request.tool_call_id().map(wire_tool_call),
            SystemTime::now(),
        );
    }

    pub(in super::super) fn withdraw_approval(
        &mut self,
        control: &mpsc::UnboundedSender<TurnControl>,
        id: ApprovalId,
    ) {
        self.withdraw(
            control,
            |waiting| matches!(waiting, Waiting::Approval(open) if *open == id),
        );
    }

    /// A stop closes pending approvals even if the parent already finished
    /// its turn. The children keep running with a denial, never a grant.
    pub(in super::super) fn cancel_child_approvals(&mut self) {
        self.open.retain(|id, open| {
            let (Asker::Subagent(_), Waiting::Approval(approval)) = (&open.asker, &open.waiting)
            else {
                return true;
            };
            self.events.push(resolved(*id, Resolution::Withdrawn));
            self.answers.push((
                open.control.clone(),
                TurnControl::RespondApproval {
                    id: *approval,
                    decision: cancelled_approval(),
                },
            ));
            false
        });
    }
}
