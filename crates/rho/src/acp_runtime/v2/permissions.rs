//! The v2 client's answers to the agent's permission asks.
//!
//! A call of a tool the run serves is allowed once, as on v1: the run's
//! own tools decide each call as it runs. Rho answers no other ask on v2
//! yet; it declines them (`cancelled`), so nothing runs that the policy did
//! not allow.

use super::tool_calls;
use crate::acp_runtime::{driver::Deciders, policy::AcpAgentPolicy};
use agent_client_protocol::v2::schema as v2;

/// The answer to `request`: an option that allows it once, else
/// `cancelled`.
pub(super) fn answer<P: AcpAgentPolicy>(
    request: &v2::RequestPermissionRequest,
    deciders: &Deciders<'_, P>,
) -> v2::RequestPermissionOutcome {
    let allowed = served_call(request, deciders)
        .then(|| {
            request
                .options
                .iter()
                .find(|option| option.kind == v2::PermissionOptionKind::AllowOnce)
        })
        .flatten();
    match allowed {
        Some(option) => v2::RequestPermissionOutcome::Selected(v2::SelectedPermissionOutcome::new(
            option.option_id.clone(),
        )),
        None => v2::RequestPermissionOutcome::Cancelled(v2::CancelledPermissionOutcome::new()),
    }
}

/// Whether `request` asks about a call of a tool the run serves.
fn served_call<P: AcpAgentPolicy>(
    request: &v2::RequestPermissionRequest,
    deciders: &Deciders<'_, P>,
) -> bool {
    let Some(v2::RequestPermissionSubject::ToolCall(subject)) = &request.subject else {
        return false;
    };
    let call = tool_calls::v1_update(&subject.tool_call);
    deciders.served_tool((&call).into()).is_some()
}
