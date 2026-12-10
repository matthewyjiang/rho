//! `rho/session_control/act`: the daemon runs one call of its core for a
//! front end on its machine, as `rho mcp serve`, which sends it every call.
//! The call runs through the core the daemon's sessions' `sessions` tool
//! runs through ([`super::shared`]), with the daemon's links, so a holder's
//! session cap counts its sessions in one table whichever process called,
//! and `machine` and qualified session ids reach linked machines as they do
//! for a session's tool. The front end names who calls and what it may do;
//! the daemon trusts it as any client of its socket, which only a process
//! of its machine reaches (`rho_protocol::ControlService`).

use rho_protocol::{
    ControlAction, ControlHolder, ControlLimits, ControlService, ErrorCode, RpcError,
    SessionControlActParams, SessionControlActResponse, SessionControlFailure,
};
use serde_json::{Map, Value};

use super::{shared, Action, Caller, ControlError, Grant, Holder, Limits};
use crate::caller_context::{CallerContext, Scope};

/// What answers `rho/session_control/act` in the daemon.
pub(crate) struct FrontEnds;

impl ControlService for FrontEnds {
    async fn act(
        &self,
        params: SessionControlActParams,
    ) -> Result<SessionControlActResponse, RpcError> {
        act(params).await
    }
}

/// The params of `caller`'s call of `action` with `arguments`, as a front
/// end outside the daemon sends it; [`act`] reads them back as the same
/// call. A session's caller calls the core through its own tool instead.
pub(crate) fn params_of(
    caller: &Caller,
    action: Action,
    arguments: Map<String, Value>,
) -> Result<SessionControlActParams, ControlError> {
    let holder = match &caller.grant.holder {
        Holder::Local(server) => ControlHolder::Local {
            server: server.clone(),
        },
        Holder::Token(name) => ControlHolder::Token { name: name.clone() },
        Holder::Session(session) => {
            return Err(ControlError::Invalid(format!(
                "session {session} calls session control through its own `sessions` tool"
            )))
        }
    };
    let context = CallerContext {
        depth: caller.depth,
        scope: caller.grant.scope.clone(),
    };
    let Limits {
        max_sessions,
        max_depth,
    } = caller.limits;
    Ok(SessionControlActParams::new(
        holder,
        context.into(),
        ControlLimits::new(max_sessions, max_depth),
        caller.environment.clone(),
        wire_action(action),
        arguments,
    ))
}

/// Runs, or with `check_only` only checks, the call `params` names.
async fn act(params: SessionControlActParams) -> Result<SessionControlActResponse, RpcError> {
    let SessionControlActParams {
        holder,
        grant,
        limits,
        environment,
        action,
        arguments,
        check_only,
        ..
    } = params;
    let holder = holder_of(holder)?;
    let action = action_of(action)?;
    tracing::debug!(
        ?holder,
        action = action.name(),
        check_only,
        "session control for a front end"
    );
    // The grant names the caller's scope already narrowed, so the holder's
    // own reaches everything and takes the grant's.
    let caller = Caller::new(
        Grant {
            holder,
            scope: Scope::FULL,
        },
        &CallerContext::from(grant),
        environment,
        Limits {
            max_sessions: limits.max_sessions,
            max_depth: limits.max_depth,
        },
    );
    let core = shared();
    let checked = core
        .check(&caller, action, arguments)
        .await
        .map_err(failed)?;
    if check_only {
        return Ok(SessionControlActResponse::checked());
    }
    let result = core.run(&caller, checked).await.map_err(failed)?;
    Ok(SessionControlActResponse::ran(result))
}

fn holder_of(holder: ControlHolder) -> Result<Holder, RpcError> {
    match holder {
        ControlHolder::Local { server } => Ok(Holder::Local(server)),
        ControlHolder::Token { name } => Ok(Holder::Token(name)),
        // A holder of a newer protocol, which the params never read.
        _ => Err(RpcError::new(
            ErrorCode::InvalidParams,
            "a holder this daemon does not know",
        )),
    }
}

fn wire_action(action: Action) -> ControlAction {
    match action {
        Action::List => ControlAction::List,
        Action::Read => ControlAction::Read,
        Action::New => ControlAction::New,
        Action::Prompt => ControlAction::Prompt,
        Action::Steer => ControlAction::Steer,
        Action::Cancel => ControlAction::Cancel,
        Action::Wait => ControlAction::Wait,
        Action::Answer => ControlAction::Answer,
    }
}

fn action_of(action: ControlAction) -> Result<Action, RpcError> {
    match action {
        ControlAction::List => Ok(Action::List),
        ControlAction::Read => Ok(Action::Read),
        ControlAction::New => Ok(Action::New),
        ControlAction::Prompt => Ok(Action::Prompt),
        ControlAction::Steer => Ok(Action::Steer),
        ControlAction::Cancel => Ok(Action::Cancel),
        ControlAction::Wait => Ok(Action::Wait),
        ControlAction::Answer => Ok(Action::Answer),
        // An action of a newer protocol, which the params never read.
        _ => Err(RpcError::new(
            ErrorCode::InvalidParams,
            "an action this daemon does not know",
        )),
    }
}

/// The error a front end reads for `error`: its text as the caller sees
/// it, and its kind.
fn failed(error: ControlError) -> RpcError {
    let failure = SessionControlFailure::new(error.kind());
    let data = serde_json::to_value(failure).unwrap_or_default();
    RpcError::new(ErrorCode::SessionControlFailed, error.to_string()).with_data(data)
}
