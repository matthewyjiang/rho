//! The error a session the daemon could not open answers with.

use rho_protocol::{ErrorCode, RpcError};

use crate::{agent::AgentRuntime, app::session_runtime::CredentialFailure};

/// The error for a session the daemon could not open: `ModelRequired` when
/// it needed the conversation model and nobody has chosen one,
/// `InvalidParams` for a [`rho_protocol::SessionSetup::model`] it cannot run,
/// `SignInRequired` when signing in can fix it, in Rho's words with the
/// full cause only in the daemon's log, else `SessionOpenFailed`.
pub(super) fn open_failed(error: anyhow::Error) -> RpcError {
    if let Some(required) = error.downcast_ref::<crate::config::ModelRequired>() {
        return RpcError::new(
            ErrorCode::ModelRequired,
            format!("could not open session: {required}"),
        );
    }
    if let Some(refused) = error.downcast_ref::<crate::app::session_options::ModelRefused>() {
        return RpcError::new(
            ErrorCode::InvalidParams,
            format!("could not open session: {refused}"),
        );
    }
    if let Some(refused) = error.downcast_ref::<NotForSessions>() {
        let data =
            rho_protocol::AgentNotForSessions::new(refused.agent.clone(), refused.runtime.into());
        return RpcError::new(
            ErrorCode::AgentNotForSessions,
            format!("could not open session: {refused}"),
        )
        .with_data(serde_json::to_value(data).expect("an agent refusal serializes"));
    }
    match CredentialFailure::find(&error) {
        Some(failure) => {
            tracing::warn!(error = format!("{error:#}"), "session needs a sign-in");
            RpcError::new(
                ErrorCode::SignInRequired,
                format!("could not open session: {}", failure.message()),
            )
        }
        None => RpcError::new(
            ErrorCode::SessionOpenFailed,
            format!("could not open session: {error:#}"),
        ),
    }
}

/// A session asked to run as `agent`, a definition on another runtime than
/// rho's: only that runtime's built-in agent runs a session on it, which
/// `rho/session/new`'s `runtime` picks. Such an agent runs through the
/// `agent` tool.
#[derive(Debug, thiserror::Error)]
#[error(
    "agent '{agent}' runs on {}, which runs a session only as its built-in agent; open the session on that runtime instead",
    runtime.as_str()
)]
pub(super) struct NotForSessions {
    pub(super) agent: String,
    pub(super) runtime: AgentRuntime,
}

#[cfg(test)]
#[path = "open_failed_tests.rs"]
mod tests;
