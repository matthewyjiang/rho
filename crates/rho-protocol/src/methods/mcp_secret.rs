//! The secrets MCP servers read from the daemon's own credential store
//! (#2103): a server's `env_from_secret` and `headers_from_secret` name them,
//! and `rho/mcp/secret/*` stores and deletes them.
//!
//! A secret belongs to one server identity and is read when the server
//! connects, so storing one needs no daemon restart, and it is the same
//! whichever machine the client runs on. The daemon never returns a value.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Check whether a secret is stored, even for a server outside `config.toml`.
/// Returns no value. Older daemons answer [`crate::ErrorCode::MethodNotFound`].
pub const MCP_SECRET_STATUS: &str = "rho/mcp/secret/status";
/// Store a secret of an MCP server, replacing any. A session's servers read
/// it when they next connect. Like [`super::AUTH_KEY`], it needs no
/// capability: it writes a value and reads none back. A daemon that predates
/// it answers [`crate::ErrorCode::MethodNotFound`].
pub const MCP_SECRET_SET: &str = "rho/mcp/secret/set";
/// Delete a secret of an MCP server.
pub const MCP_SECRET_DELETE: &str = "rho/mcp/secret/delete";

/// Params of [`MCP_SECRET_STATUS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpSecretStatusParams {
    /// The server's identity.
    pub server: String,
    /// The name in `env_from_secret` or `headers_from_secret`.
    pub name: String,
}

impl McpSecretStatusParams {
    /// Names the stored secret to check.
    pub fn new(server: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            server: server.into(),
            name: name.into(),
        }
    }
}

/// Result of [`MCP_SECRET_STATUS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpSecretStatusResponse {
    /// Whether the daemon's credential store held a value at the time of the check.
    pub stored: bool,
}

impl McpSecretStatusResponse {
    /// Reports presence without returning the secret.
    pub fn new(stored: bool) -> Self {
        Self { stored }
    }
}

/// Params of [`MCP_SECRET_SET`].
///
/// The value travels only over the daemon's connection and the daemon never
/// logs it. `Debug` shows `[redacted]` in its place.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpSecretSetParams {
    /// The server's identity, its name under `[mcp.servers]`.
    pub server: String,
    /// The secret's name, as the server's `env_from_secret` or
    /// `headers_from_secret` lists it: ASCII letters, digits, `-` and `_`.
    pub name: String,
    /// The value. Must not be empty.
    pub value: String,
}

impl McpSecretSetParams {
    /// Builds it from each of its fields.
    pub fn new(
        server: impl Into<String>,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self {
            server: server.into(),
            name: name.into(),
            value: value.into(),
        }
    }
}

impl fmt::Debug for McpSecretSetParams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpSecretSetParams")
            .field("server", &self.server)
            .field("name", &self.name)
            .field("value", &"[redacted]")
            .finish()
    }
}

/// Result of [`MCP_SECRET_SET`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpSecretSetResponse {}

/// Params of [`MCP_SECRET_DELETE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpSecretDeleteParams {
    /// The server's identity.
    pub server: String,
    /// The secret's name.
    pub name: String,
}

impl McpSecretDeleteParams {
    /// Builds it from each of its fields.
    pub fn new(server: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            server: server.into(),
            name: name.into(),
        }
    }
}

/// Result of [`MCP_SECRET_DELETE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpSecretDeleteResponse {
    /// Whether a value was stored.
    pub deleted: bool,
}

impl McpSecretDeleteResponse {
    /// Builds it from each of its fields.
    pub fn new(deleted: bool) -> Self {
        Self { deleted }
    }
}
