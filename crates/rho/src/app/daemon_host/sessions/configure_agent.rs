//! A change to a session an agent of another runtime runs: its
//! permission mode, a model of its own runtime, its runtime options until
//! its first turn starts, and, where it delegates, what the sessions it
//! starts open with. Everything else is rho's loop's own.

use rho_protocol::{self as wire, ErrorCode, RpcError};

use super::{
    super::{acp_turns::AcpTurns, capabilities, options, LoadedSession},
    invalid, setting_error, started_model, Change,
};
use crate::{
    app::{
        daemon_host::runtimes,
        session_runtime::{ensure_auto_classifier_model, StartedSessions},
    },
    permission::PermissionMode,
    runtime_options::RuntimeOptions,
};

/// Applies `change` to `turns`, an agent's session, for its next turn on:
/// its permission mode, its model, of its agent's provider, its runtime
/// options, or what the sessions it starts open with. Anything else is the
/// agent's own. Answers with the session's options, which its clients are
/// told.
pub(super) async fn agent_change(
    session: &LoadedSession,
    turns: &mut AcpTurns,
    change: Change,
) -> Result<wire::SessionOptions, RpcError> {
    // What the capability table refuses was refused before the change
    // queued (see `Sessions::apply_change`); these arms back it up.
    let needs = change.capability(session.runtime);
    if needs == wire::SessionCapability::Delegation {
        session.require(needs)?;
    }
    let changed = match change {
        Change::PermissionMode(mode) => turns.set_permission_mode(mode),
        Change::Model { model, .. } if needs == wire::SessionCapability::SwitchModel => {
            turns.set_model(model.model)
        }
        Change::StartedSessionPermissionMode(mode) => {
            if let Some(mode) = mode {
                check_mode(session, mode).await?;
            }
            let chosen = turns.started_sessions().with_permission_mode(mode);
            return choose(session, turns, chosen);
        }
        Change::StartedSessionRuntime { runtime, model } => {
            let auths = options::available_auths(session.environment.credentials()).await;
            // The session's own model is none of rho's to switch from.
            let model = started_model(runtime, model, /*current*/ None, &auths)?;
            let chosen = turns
                .started_sessions()
                .with_runtime(runtime, model)
                .map_err(setting_error)?;
            return choose(session, turns, chosen);
        }
        Change::StartedSessionReasoning(reasoning) => {
            let chosen = turns
                .started_sessions()
                .with_reasoning(reasoning)
                .map_err(setting_error)?;
            return choose(session, turns, chosen);
        }
        // Its `agent` tool finds the definitions again at each call.
        Change::AgentCatalog => return Ok(session.feed.options()),
        Change::Model { .. }
        | Change::Reasoning(_)
        | Change::FastMode { .. }
        | Change::PersistentReasoning { .. }
        | Change::Context { .. }
        | Change::AddDirectory(_)
        | Change::ModelCatalog
        | Change::SelectNode(_)
        | Change::RewindWorkspace { .. } => {
            return Err(capabilities::rho_only(session.runtime, needs))
        }
        Change::RuntimeOptions(options) => {
            // Refused before the change queued for a turn that had started
            // then; this one, for the turn it queued behind.
            session
                .require(needs)
                .map_err(|refused| naming(&options, refused))?;
            runtimes::check_runtime_options(session.runtime, &options).map_err(invalid)?;
            turns.set_runtime_options(options)
        }
    };
    changed.map_err(|error| {
        RpcError::new(
            ErrorCode::InvalidParams,
            format!("could not change the session: {error:#}"),
        )
    })?;
    session.set_claude_model(turns.claude_model());
    session.feed.update_options(turns.options());
    session
        .feed
        .update_runtime_options(turns.runtime_options().clone().into());
    Ok(session.feed.options())
}

/// Refuses `mode` for the sessions `session` starts when they could not run
/// it, as Auto without a permission-classifier model, checked against the
/// classifier models as they are now, as on rho's loop.
async fn check_mode(session: &LoadedSession, mode: PermissionMode) -> Result<(), RpcError> {
    let mut config = (*session.config_for_permission_change().await).clone();
    config.permission_mode = mode;
    ensure_auto_classifier_model(&config, session.environment.credentials().as_ref())
        .map_err(|error| invalid(error.to_string()))
}

/// Opens the sessions `turns`, `session`'s, starts with `chosen`, saved
/// first, and tells its clients. Answers with the session's own options,
/// which the choice leaves as they were.
fn choose(
    session: &LoadedSession,
    turns: &mut AcpTurns,
    chosen: StartedSessions,
) -> Result<wire::SessionOptions, RpcError> {
    turns.choose_started_sessions(chosen).map_err(|error| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("could not change the session's settings: {error:#}"),
        )
    })?;
    session
        .feed
        .update_started_session_defaults(options::started_session_defaults(
            turns.started_sessions(),
        ));
    Ok(session.feed.options())
}

/// `refused`, the refusal of a change to `options`, saying which options
/// could not be set.
pub(super) fn naming(options: &RuntimeOptions, refused: RpcError) -> RpcError {
    let named = match options.is_empty() {
        true => "the session's runtime options".to_owned(),
        false => options.named(),
    };
    RpcError {
        message: format!("could not set {named}: {}", refused.message),
        ..refused
    }
}
