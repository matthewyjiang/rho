//! Listing a loaded session's commands again from their files, so a prompt
//! template, skill, workflow or agent definition added since it opened is in
//! its menu without a turn.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{SessionCommand, SessionId};

/// Read a loaded session's command files again (prompt templates, skills,
/// workflows and agent definitions), and answer the commands the session
/// lists now. It does not wait for the session's turn: the tools and MCP
/// prompts the list depends on stay as the session last reported them. A
/// client sends it when a person may have added a file, as rho's TUI does
/// when its command palette opens. When the list changed, every attached client
/// also gets [`super::SessionEvent::OptionsChanged`]; the answer may arrive
/// before that event, so a client that waits on it reads the answer's
/// `commands`. A session on another runtime, whose agent lists its own
/// commands, answers the ones it lists. An unloaded session is
/// [`crate::ErrorCode::SessionNotLoaded`], and an id nothing is saved under
/// [`crate::ErrorCode::SessionNotFound`]. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_COMMANDS_REFRESH: &str = "rho/session/commands/refresh";

/// Params of [`SESSION_COMMANDS_REFRESH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionCommandsRefreshParams {
    pub session: SessionId,
}

impl SessionCommandsRefreshParams {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId) -> Self {
        Self { session }
    }
}

/// Result of [`SESSION_COMMANDS_REFRESH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionCommandsRefreshResponse {
    /// The commands the session lists now, as
    /// [`super::SessionOptions::commands`] has them.
    pub commands: Vec<SessionCommand>,
}

impl SessionCommandsRefreshResponse {
    /// Builds it from each of its fields.
    pub fn new(commands: Vec<SessionCommand>) -> Self {
        Self { commands }
    }
}
