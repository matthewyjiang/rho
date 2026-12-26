//! Starting one MCP server to see whether it works, without keeping it or
//! storing anything: the "Test connection" of a settings form.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ClientEnvironment, McpSecretSlot, McpToolInfo, SecretValue};

/// Start one MCP server as a session would, list its tools, then stop it.
/// The server is one `config.toml` holds, or a draft not saved yet. It never
/// writes `config.toml` or a stored secret; a saved server's refreshed OAuth
/// tokens are saved, as a session's are. The start runs under
/// the startup budget a session's does, and the answer says how it ended
/// ([`McpProbeOutcome`]). Needs capability `answer`, since it runs a
/// command. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const MCP_PROBE: &str = "rho/mcp/probe";

/// Params of [`MCP_PROBE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpProbeParams {
    pub server: McpProbeServer,
    /// The asking client's environment, which the server starts in, and
    /// reads `env_from_env` and `headers_from_env` from, as a session that
    /// client opens would start it.
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl McpProbeParams {
    /// Builds it from each of its fields.
    pub fn new(server: McpProbeServer, environment: ClientEnvironment) -> Self {
        Self {
            server,
            environment,
        }
    }
}

/// Which server to start. The daemon reads it, so it has no `Unknown`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpProbeServer {
    /// Server `identity` of `config.toml`'s `[mcp.servers]`, as saved, with
    /// its stored secrets.
    Saved { identity: String },
    /// A server as a settings form holds it before saving.
    Draft(McpProbeDraft),
}

/// A server not saved yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpProbeDraft {
    /// The name it will be saved under, which keys its stored secrets and
    /// OAuth tokens: a secret of its `env_from_secret` or
    /// `headers_from_secret` that `secrets` leaves out is read from the
    /// store under this name. Absent for a server not named yet, whose
    /// secrets must all be in `secrets`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// Its table as `config.toml` would hold it under `[mcp.servers]`, as
    /// JSON: the `value` of a [`super::McpServerChange::Put`].
    pub value: Value,
    /// Values for secrets its `env_from_secret` or `headers_from_secret`
    /// names, typed into the form and not stored yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<McpProbeSecret>,
    /// The `headers` and `env` entries of the saved server `identity` names
    /// that the draft keeps, as a [`super::McpServerChange::Put`] keeps them
    /// with [`super::SecretSource::Keep`]: [`super::MCP_CONFIG_GET`] names
    /// them without their values, so the form cannot send them. The probe
    /// starts the server with them and never returns them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<McpSecretSlot>,
}

impl McpProbeDraft {
    /// A draft of `value` with no name and no secret values.
    pub fn new(value: Value) -> Self {
        Self {
            identity: None,
            value,
            secrets: Vec::new(),
            keep: Vec::new(),
        }
    }

    /// This draft, to be saved as `identity`.
    pub fn with_identity(self, identity: impl Into<String>) -> Self {
        Self {
            identity: Some(identity.into()),
            ..self
        }
    }

    /// This draft, with `secrets` filling the secrets they name.
    pub fn with_secrets(self, secrets: Vec<McpProbeSecret>) -> Self {
        Self { secrets, ..self }
    }

    /// This draft, keeping the saved server's `headers` and `env` entries
    /// `keep` names.
    pub fn with_keep(self, keep: Vec<McpSecretSlot>) -> Self {
        Self { keep, ..self }
    }
}

/// The value of one secret a draft names. `Debug` leaves the value out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpProbeSecret {
    /// A name in the draft's `env_from_secret` or `headers_from_secret`.
    pub name: String,
    /// Not empty: a daemon answers [`crate::ErrorCode::InvalidParams`].
    pub value: SecretValue,
}

impl McpProbeSecret {
    /// Builds it from each of its fields.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: SecretValue::new(value),
        }
    }
}

/// Result of [`MCP_PROBE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpProbeResponse {
    pub outcome: McpProbeOutcome,
    /// The tools [`McpProbeOutcome::Connected`] names, in the same order, each
    /// with the mark the started server's `tools` table gives it. Absent for
    /// any other outcome, and from a daemon that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): make McpProbeOutcome::Connected's tools a Vec<McpToolInfo> and remove McpProbeResponse::tools.
    ///
    /// A variant's field cannot change its type or gain a sibling in a minor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<McpToolInfo>>,
}

impl McpProbeResponse {
    /// Builds it from each of its fields.
    pub fn new(outcome: McpProbeOutcome) -> Self {
        Self {
            outcome,
            tools: None,
        }
    }

    /// This answer, with the connected server's `tools`.
    pub fn with_tools(self, tools: Vec<McpToolInfo>) -> Self {
        Self {
            tools: Some(tools),
            ..self
        }
    }
}

/// How a probe's start ended. Each carries what a person needs to fix it;
/// `stderr_tail` is the end of what a stdio server wrote to its standard
/// error, absent for a Streamable HTTP server and when it wrote none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpProbeOutcome {
    /// It connected and listed its tools: `tools` are the names a session
    /// would take, after its `tools` filter, in the order it listed them.
    Connected {
        /// The name and version it gave at `initialize`, when it gave them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_version: Option<String>,
        tools: Vec<String>,
        /// From the start until it listed its tools, in milliseconds.
        elapsed_ms: u64,
    },
    /// It was not started, because secrets it reads hold no value, in the
    /// draft or in the store.
    NeedsSecret { missing: Vec<McpSecretSlot> },
    /// It signs in with OAuth and no tokens are stored for it, which a
    /// probe does not ask for; [`crate::MCP_LOGIN`] signs it in, as a
    /// person chooses to. A draft named after a saved server with the
    /// saved `url` and `oauth` reads that server's tokens.
    NeedsLogin { error: String },
    /// Its program could not be started: `error` says why, such as a
    /// command not found on the session's `PATH`.
    SpawnFailed { error: String },
    /// Its program closed the connection before it answered, and exited.
    /// `exit_code` is absent when a signal ended it.
    Exited {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stderr_tail: Option<String>,
    },
    /// Anything else: a handshake or tool list the server answered with an
    /// error, an unreachable URL, a credential store that could not be
    /// read. `error` says why, on one line.
    Failed {
        error: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stderr_tail: Option<String>,
    },
    /// It did not connect and list its tools within `limit_secs`, the
    /// startup budget a session's servers get.
    TimedOut {
        limit_secs: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stderr_tail: Option<String>,
    },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
