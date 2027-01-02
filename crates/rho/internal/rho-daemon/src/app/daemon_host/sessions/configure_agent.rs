//! A change to a session an agent of another runtime runs: its
//! permission mode, a model of its own runtime, its runtime options until
//! its first turn starts. Future children are configured separately.

use rho_protocol::{self as wire, ErrorCode, RpcError};

use super::{
    super::{acp_turns::AcpTurns, capabilities, LoadedSession},
    invalid, Change,
};
use crate::app::daemon_host::runtimes;
use rho_other_agents::runtime_options::RuntimeOptions;

/// Applies `change` to `turns`, an agent's session, for its next turn on:
/// its permission mode, its model, of its agent's provider, its runtime
/// options. Anything else is the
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
        Change::PermissionMode(mode) => session.set_agent_mode(turns, mode).await,
        Change::Model { model, .. } if needs == wire::SessionCapability::SwitchModel => {
            turns.set_model(model.model)
        }
        Change::AgentCatalog => return Ok(session.feed.options()),
        Change::Model { .. }
        | Change::Reasoning(_)
        | Change::FastMode { .. }
        | Change::PersistentReasoning { .. }
        | Change::Context { .. }
        | Change::AddDirectory(_)
        | Change::RemoveDirectory(_)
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
    session.update_options(turns.options());
    session
        .feed
        .update_runtime_options(turns.runtime_options().clone().into());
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
