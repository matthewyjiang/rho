//! One tool of an MCP server, with whether it only reads.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A tool a server lists and its `tools` filter keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpToolInfo {
    /// The name its server gives it.
    pub name: String,
    /// Whether the user says it only reads: `read_only` in the server's
    /// `tools` table of `config.toml` names it, or holds `*`, which says it of
    /// the whole server. Absent when the user can't say so, as for a server
    /// from a plugin or a client. A client changes it with a
    /// [`super::MCP_CONFIG_SET`] put of the server. A tool a server names `*`
    /// can't be marked alone: that name marks the whole server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    /// What the server says of itself with `readOnlyHint`; absent when it
    /// says nothing. It decides nothing: a client may only suggest it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
}

impl McpToolInfo {
    /// Builds it from each of its fields.
    pub fn new(
        name: impl Into<String>,
        read_only: Option<bool>,
        read_only_hint: Option<bool>,
    ) -> Self {
        Self {
            name: name.into(),
            read_only,
            read_only_hint,
        }
    }
}
