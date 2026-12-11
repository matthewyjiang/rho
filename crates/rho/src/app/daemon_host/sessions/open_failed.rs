//! The error a session the daemon could not open answers with.

use rho_protocol::{ErrorCode, RpcError};

use crate::{
    agent::AgentRuntime,
    app::{agent_binding::ExternalAgent, session_runtime::CredentialFailure},
    permission::PermissionMode,
};

/// The error for a session the daemon could not open: `ModelRequired` when
/// it needed the conversation model and nobody has chosen one,
/// `InvalidParams` for a [`rho_protocol::SessionSetup::model`] it cannot run,
/// `PermissionModeUnsupported` for a mode its runtime does not take,
/// `SignInRequired` when signing in can fix it, in Rho's words with the
/// full cause only in the daemon's log, else `SessionOpenFailed`.
pub(super) fn open_failed(error: anyhow::Error) -> RpcError {
    if let Some(refused) = error.downcast_ref::<ModeUnsupported>() {
        return mode_unsupported(
            refused.runtime,
            refused.mode,
            &refused.available,
            format!("could not open session: {refused}"),
        );
    }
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

/// A new session's permission mode, the one its client asked for or else
/// its config's, which its runtime does not take: why, and the modes it
/// takes, strictest first.
#[derive(Debug, thiserror::Error)]
#[error(
    "{} can't run {}; it takes {}: {reason}",
    runtime.display_name(),
    mode.label(),
    labels(available)
)]
pub(super) struct ModeUnsupported {
    runtime: AgentRuntime,
    mode: PermissionMode,
    available: Vec<PermissionMode>,
    reason: String,
}

impl ModeUnsupported {
    /// `agent` refusing to run in `mode`, as `refused` says.
    pub(super) fn of(agent: &ExternalAgent, mode: PermissionMode, refused: &anyhow::Error) -> Self {
        Self {
            runtime: agent.runtime(),
            mode,
            available: PermissionMode::strictest_first(agent.permission_modes()),
            reason: format!("{refused:#}").trim_end_matches('.').to_owned(),
        }
    }
}

/// The `PermissionModeUnsupported` error saying `message`, whose data names
/// `runtime`, which does not take `mode`, and the modes it takes,
/// `available`, strictest first: a new session's refusal, or a runtime
/// switch's.
pub(super) fn mode_unsupported(
    runtime: AgentRuntime,
    mode: PermissionMode,
    available: &[PermissionMode],
    message: String,
) -> RpcError {
    let data = rho_protocol::PermissionModeUnsupported::new(
        runtime.into(),
        mode.into(),
        available.iter().map(|&mode| mode.into()).collect(),
    );
    RpcError::new(ErrorCode::PermissionModeUnsupported, message)
        .with_data(serde_json::to_value(data).expect("a mode refusal serializes"))
}

/// `modes` as a person reads them, or "no mode".
pub(super) fn labels(modes: &[PermissionMode]) -> String {
    match modes {
        [] => "no mode".to_owned(),
        modes => modes
            .iter()
            .map(|mode| mode.label())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

#[cfg(test)]
#[path = "open_failed_tests.rs"]
mod tests;
