//! A person's answer to a secret ask (`mcp_request_secret`): the daemon
//! stores the value where `rho/mcp/secret/set` does, then tells the turn
//! only whether it stored it, so the value never reaches the session, its
//! transcript, its hooks, or other clients.

use std::sync::Arc;

use rho_protocol::{InputRequestId, RpcError, SecretValue};

use super::{inputs::invalid, LoadedSession};
use crate::{app::daemon_host::mcp_secrets, tools::mcp::secret_tool::SecretOutcome};

/// Takes secret ask `request` out with `value`, stores it, and tells the
/// turn. An empty value, or a request that is not an open secret ask,
/// leaves the request as it was. A store that fails fails the answer and
/// the tool call both; the request is gone, so the agent may ask again.
pub(super) async fn answer(
    session: &Arc<LoadedSession>,
    request: InputRequestId,
    value: SecretValue,
) -> Result<(), RpcError> {
    if value.expose().is_empty() {
        return Err(invalid("a secret must not be empty"));
    }
    let taken = session.change_inputs(|inputs| inputs.take_secret(request))?;
    let stored = mcp_secrets::store(
        taken.server.clone(),
        taken.name.clone(),
        value.expose().to_owned(),
    )
    .await;
    taken.settle(match &stored {
        Ok(()) => SecretOutcome::Stored,
        Err(error) => SecretOutcome::NotStored(error.message.clone()),
    });
    stored
}
