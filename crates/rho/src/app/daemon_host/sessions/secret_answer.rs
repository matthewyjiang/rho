//! A person's answer to a secret ask: the daemon puts the value where the
//! ask's target says, the session's commands' environment
//! (`request_secret`) or the store `rho/mcp/secret/set` writes
//! (`mcp_request_secret`), then tells the turn only that it did, so the
//! value never reaches the session's model, its transcript, its hooks, or
//! other clients.

use std::sync::Arc;

use rho_protocol::{ErrorCode, InputRequestId, RpcError, SecretValue};
use zeroize::Zeroizing;

use super::{inputs::invalid, LoadedSession};
use crate::{app::daemon_host::mcp_secrets, tools::request_secret::SecretTarget};

/// Gives `value` to secret ask `request`'s target. The request stays open
/// while the value is put there and is answered once it is. An empty value,
/// or a request that is not an open secret ask, leaves the request as it
/// was. A target that refuses the value fails the answer and leaves the
/// request open, so the person may give it again or decline.
pub(super) async fn answer(
    session: &Arc<LoadedSession>,
    request: InputRequestId,
    value: SecretValue,
) -> Result<(), RpcError> {
    if value.expose().is_empty() {
        return Err(invalid("a secret must not be empty"));
    }
    let target = session.change_inputs(|inputs| inputs.begin_secret(request))?;
    let given = match target {
        SecretTarget::Session { name, turn } => session
            .environment
            .give_secret(name, Zeroizing::new(value.expose().to_owned()), turn)
            .map_err(|refused| RpcError::new(ErrorCode::InvalidParams, refused.to_string())),
        SecretTarget::McpServer { server, name, .. } => {
            mcp_secrets::store(server, name, value.expose().to_owned()).await
        }
    };
    session.change_inputs(|inputs| inputs.end_secret(request, given.is_ok()));
    given
}
