//! What [`super::SESSION_MCP`] and [`super::SESSION_MCP_RELOAD`] answers carry beyond
//! [`SessionMcpInventory`]: the stored secrets each server waits for, and its
//! tools.
//!
//! # Next major
//!
//! NEXT_MAJOR(rho-protocol): add missing_secrets and tools to SessionMcpServer and remove SessionMcpInventoryAnswer, SessionMcpServerAnswer, SessionMcpReloadAnswer, SessionMcpAnswered, SessionMcpReloadAnswered, Service::answer_session_mcp and Service::answer_session_mcp_reload.
//!
//! `SessionMcpServer` and `SessionMcpInventory` have only public fields and
//! are not `#[non_exhaustive]`, so a field is a major change. Until then
//! these types are the inventory with what `SessionMcpServer` cannot take
//! beside each server, and the schema publishes both methods' results as
//! them. A client that reads only [`SessionMcpInventory`] ignores the rest;
//! one that reads these types asks with [`super::SessionMcpAnswered`] and
//! [`super::SessionMcpReloadAnswered`].

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    McpSecretSlot, McpToolInfo, SessionMcpInventory, SessionMcpMode, SessionMcpReloadOutcome,
    SessionMcpReloadResponse, SessionMcpServer,
};

/// [`SessionMcpInventory`] as [`super::SESSION_MCP`] answers it, each server with
/// the stored secrets it waits for.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add missing_secrets and tools to SessionMcpServer and remove SessionMcpInventoryAnswer, SessionMcpServerAnswer, SessionMcpReloadAnswer, SessionMcpAnswered, SessionMcpReloadAnswered, Service::answer_session_mcp and Service::answer_session_mcp_reload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionMcpInventoryAnswer {
    /// The configuration file the session was opened with, not the client's.
    pub config_path: PathBuf,
    /// Why the session did or did not load native MCP servers.
    pub mode: SessionMcpMode,
    /// Configured servers in inventory order, including disabled and failed ones.
    pub servers: Vec<SessionMcpServerAnswer>,
    /// Whether the session still loads the tool sources it opened with, its
    /// MCP servers and OpenAPI sources. Its prompts wait until it has. No
    /// server reads [`super::SessionMcpStatus::Connecting`] for an OpenAPI source,
    /// so this is the only sign that one loads.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool_sources_loading: bool,
}

impl SessionMcpInventoryAnswer {
    /// Builds it from each of its fields: the way to build it until the
    /// next major.
    pub fn new(
        config_path: PathBuf,
        mode: SessionMcpMode,
        servers: Vec<SessionMcpServerAnswer>,
        tool_sources_loading: bool,
    ) -> Self {
        Self {
            config_path,
            mode,
            servers,
            tool_sources_loading,
        }
    }
}

/// The answer of a daemon that does not say which secrets a server waits
/// for.
impl From<SessionMcpInventory> for SessionMcpInventoryAnswer {
    fn from(inventory: SessionMcpInventory) -> Self {
        let servers = inventory.servers.into_iter().map(Into::into).collect();
        Self::new(
            inventory.config_path,
            inventory.mode,
            servers,
            inventory.tool_sources_loading,
        )
    }
}

/// One server of a [`SessionMcpInventoryAnswer`]: [`SessionMcpServer`],
/// flat, the stored secrets it waits for, and its tools.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add missing_secrets and tools to SessionMcpServer and remove SessionMcpInventoryAnswer, SessionMcpServerAnswer, SessionMcpReloadAnswer, SessionMcpAnswered, SessionMcpReloadAnswered, Service::answer_session_mcp and Service::answer_session_mcp_reload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionMcpServerAnswer {
    #[serde(flatten)]
    pub server: SessionMcpServer,
    /// The stored secrets the server reads that hold no value, so it was
    /// not started, in the order its config lists them: what a client
    /// offers a field for and stores with [`crate::MCP_SECRET_SET`], under
    /// the server's identity and each slot's name. Its `kind` says where
    /// the value goes: `env` for a stdio server's variable, `header` for a
    /// Streamable HTTP server's. Empty unless the server's status is
    /// [`super::SessionMcpStatus::NeedsSecret`], and from a daemon that predates
    /// it, whose `error` alone names them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_secrets: Vec<McpSecretSlot>,
    /// The tools a connected server exports to this session, in the order it
    /// listed them. A mark set since the session opened shows here at once.
    /// Absent for a server that is not connected, and from a daemon that
    /// predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<McpToolInfo>>,
}

impl SessionMcpServerAnswer {
    /// `server`, waiting for the stored secrets `missing_secrets`.
    pub fn new(server: SessionMcpServer, missing_secrets: Vec<McpSecretSlot>) -> Self {
        Self {
            server,
            missing_secrets,
            tools: None,
        }
    }

    /// This server, exporting `tools`.
    pub fn with_tools(self, tools: Vec<McpToolInfo>) -> Self {
        Self {
            tools: Some(tools),
            ..self
        }
    }
}

/// A server from a daemon that says neither which secrets it waits for nor its
/// tools.
impl From<SessionMcpServer> for SessionMcpServerAnswer {
    fn from(server: SessionMcpServer) -> Self {
        Self::new(server, Vec::new())
    }
}

/// [`SessionMcpReloadResponse`] as [`super::SESSION_MCP_RELOAD`] answers it, its
/// inventory a [`SessionMcpInventoryAnswer`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add missing_secrets and tools to SessionMcpServer and remove SessionMcpInventoryAnswer, SessionMcpServerAnswer, SessionMcpReloadAnswer, SessionMcpAnswered, SessionMcpReloadAnswered, Service::answer_session_mcp and Service::answer_session_mcp_reload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionMcpReloadAnswer {
    /// What the reload did, or why it did nothing.
    pub outcome: SessionMcpReloadOutcome,
    /// The session's MCP inventory afterwards, as [`super::SESSION_MCP`] reads it.
    pub inventory: SessionMcpInventoryAnswer,
}

impl SessionMcpReloadAnswer {
    /// Builds it from each of its fields: the way to build it until the
    /// next major.
    pub fn new(outcome: SessionMcpReloadOutcome, inventory: SessionMcpInventoryAnswer) -> Self {
        Self { outcome, inventory }
    }
}

/// The answer of a daemon that does not say which secrets a server waits
/// for.
impl From<SessionMcpReloadResponse> for SessionMcpReloadAnswer {
    fn from(response: SessionMcpReloadResponse) -> Self {
        Self::new(response.outcome, response.inventory.into())
    }
}

#[cfg(test)]
#[path = "mcp_answer_tests.rs"]
mod tests;
