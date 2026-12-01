//! What runs a loaded session's turns: Rho's own loop, or an agent on an
//! external runtime over ACP (see [`super::acp_turns`]).
//!
//! The engine sits in the session's turn slot, which turns, settings
//! changes and the daemon's stop take one at a time either way. A request
//! that only Rho's loop can serve, such as a model change, the tree, or an
//! MCP reload, is refused for a session an agent runs ([`agent_runs_it`]).

use std::path::Path;

use rho_protocol::{ErrorCode, RpcError};
use rho_sdk::SessionId;

use super::acp_turns::AcpTurns;
use crate::{app::session_runtime::SessionRuntime, session::SessionPersistence};

pub(super) enum Engine {
    Rho(Box<SessionRuntime>),
    Acp(Box<AcpTurns>),
}

impl Engine {
    pub(super) fn session_id(&self) -> &SessionId {
        match self {
            Self::Rho(runtime) => runtime.session_id(),
            Self::Acp(turns) => turns.session_id(),
        }
    }

    pub(super) fn workspace_root(&self) -> &Path {
        match self {
            Self::Rho(runtime) => runtime.workspace_root(),
            Self::Acp(turns) => turns.workspace(),
        }
    }

    pub(super) fn persistence(&self) -> SessionPersistence {
        match self {
            Self::Rho(runtime) => runtime.persistence(),
            // An agent's own session outlives each turn's process, so its
            // daemon session is always saved.
            Self::Acp(_) => SessionPersistence::Saved,
        }
    }

    /// Whether the session has a file: always, for one an agent runs.
    pub(super) fn is_saved(&self) -> bool {
        match self {
            Self::Rho(runtime) => runtime.is_saved(),
            Self::Acp(_) => true,
        }
    }

    /// Whether work the session's turns started runs on, or holds a result:
    /// none of an agent's, whose process ends with its turn.
    pub(super) fn has_background_work(&self) -> bool {
        match self {
            Self::Rho(runtime) => runtime.has_background_work(),
            Self::Acp(_) => false,
        }
    }

    /// Rho's loop, when it runs the session.
    pub(super) fn as_rho(&self) -> Option<&SessionRuntime> {
        match self {
            Self::Rho(runtime) => Some(runtime),
            Self::Acp(_) => None,
        }
    }

    /// [`Self::as_rho`], to change it.
    pub(super) fn as_rho_mut(&mut self) -> Option<&mut SessionRuntime> {
        match self {
            Self::Rho(runtime) => Some(runtime),
            Self::Acp(_) => None,
        }
    }

    /// Tears the engine down: Rho's loop stops its tools; an agent has no
    /// process between turns.
    pub(super) async fn shutdown(self) {
        match self {
            Self::Rho(runtime) => runtime.shutdown().await,
            Self::Acp(_) => {}
        }
    }

    /// Tears down a new session whose open was refused, leaving nothing
    /// saved: Rho's loop saves nothing before its first prompt, but an
    /// agent's session wrote its file as it opened.
    pub(super) async fn discard_new(self) {
        match self {
            Self::Rho(runtime) => runtime.shutdown().await,
            Self::Acp(turns) => turns.discard(),
        }
    }
}

/// The refusal of a request that only Rho's own loop serves, `what`, for a
/// session an agent on an external runtime runs.
pub(super) fn agent_runs_it(what: &str) -> RpcError {
    RpcError::new(
        ErrorCode::InvalidParams,
        format!("the session runs on an agent of another runtime, which keeps its own {what}"),
    )
}
