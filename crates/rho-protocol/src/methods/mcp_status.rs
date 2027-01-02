//! What the daemon knows about this machine's `rho mcp serve`: the servers
//! running now, the tokens their MCP clients call with, and the webhooks
//! they post to, read-only ([`MCP_GET`]). A daemon serves it once it names
//! [`super::DaemonFeature::McpStatus`].

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{GrantAccess, GrantWorkspaces, SessionId};

/// Read what the daemon knows about this machine's `rho mcp serve`: each
/// server running now, each token with what it reaches and the MCP client
/// that last called with it, and each webhook with its last delivery.
///
/// It never returns a secret: no token's secret or hash, and of a
/// webhook's URL only its host, since the URL itself may be one. It
/// changes nothing. A connection the bridge opened for a device may call
/// it; a linked machine's may not
/// ([`crate::ErrorCode::NotForLinkedMachines`]). Each request reads the
/// servers' records and the credential store again. A daemon that
/// predates it answers [`crate::ErrorCode::MethodNotFound`].
pub const MCP_GET: &str = "rho/mcp/get";

/// Params of [`MCP_GET`]: none yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpGetParams {}

/// Result of [`MCP_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpGetResponse {
    /// Every `rho mcp serve` process running now for this daemon's rho
    /// home, oldest first. A server that stopped, or was killed, is not
    /// listed.
    pub servers: Vec<McpServeServer>,
    /// Every token the daemon's MCP server accepts, in the order `rho mcp
    /// token list` shows them.
    pub tokens: Vec<McpServeToken>,
    /// Every webhook target, in the order `rho mcp webhook list` shows
    /// them.
    pub webhooks: Vec<McpServeWebhook>,
}

impl McpGetResponse {
    pub fn new(
        servers: Vec<McpServeServer>,
        tokens: Vec<McpServeToken>,
        webhooks: Vec<McpServeWebhook>,
    ) -> Self {
        Self {
            servers,
            tokens,
            webhooks,
        }
    }
}

/// One running `rho mcp serve` process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpServeServer {
    pub transport: McpServeTransport,
    /// Its process id.
    pub pid: u32,
    /// Unix time, in seconds, when it started serving. A server that
    /// upgraded in place started again then.
    pub started_at: u64,
}

impl McpServeServer {
    /// The server on `transport`, process `pid`, serving since `started_at`.
    pub fn new(transport: McpServeTransport, pid: u32, started_at: u64) -> Self {
        Self {
            transport,
            pid,
            started_at,
        }
    }
}

/// How a server's clients reach it. Protocol minors may add transports.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpServeTransport {
    /// Over its standard input and output, for the one host that started
    /// it.
    Stdio,
    /// Over streamable HTTP, with a token.
    #[non_exhaustive]
    Http {
        /// The URL it serves on, as it printed it, such as
        /// `http://127.0.0.1:8765/mcp`.
        url: String,
    },
    /// A transport a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl McpServeTransport {
    /// [`Self::Http`], serving on `url`.
    pub fn http(url: impl Into<String>) -> Self {
        Self::Http { url: url.into() }
    }
}

/// One token of the daemon's MCP server: what it reaches, and the MCP
/// client that last called with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpServeToken {
    /// Its name, which `rho mcp token` takes.
    pub name: String,
    pub access: GrantAccess,
    /// The directories on this machine whose sessions it reaches, with
    /// everything under them, as canonical paths.
    pub workspaces: Vec<PathBuf>,
    /// The machines linked with this one it reaches (`--machine`), by the
    /// name this machine calls each, in name order.
    pub machines: Vec<McpServeTokenMachine>,
    /// When a client last called with it, and which; absent until one has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_use: Option<McpServeTokenUse>,
}

impl McpServeToken {
    /// Token `name`, with `access` in `workspaces` here and on `machines`,
    /// used by no client yet.
    pub fn new(
        name: impl Into<String>,
        access: GrantAccess,
        workspaces: Vec<PathBuf>,
        machines: Vec<McpServeTokenMachine>,
    ) -> Self {
        Self {
            name: name.into(),
            access,
            workspaces,
            machines,
            last_use: None,
        }
    }

    /// The token, last used as `last_use` says.
    pub fn with_last_use(self, last_use: Option<McpServeTokenUse>) -> Self {
        Self { last_use, ..self }
    }
}

/// A token's last use, as a server recorded it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpServeTokenUse {
    /// Unix time, in seconds. Servers write it at most about once a minute,
    /// so it may be up to a minute old.
    pub at: u64,
    /// The latest MCP client that named itself while using the token, as
    /// it did; absent until one did. A use that named no client leaves the
    /// one before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<McpServeClient>,
}

impl McpServeTokenUse {
    /// A use at `at`, by `client` if it named itself.
    pub fn new(at: u64, client: Option<McpServeClient>) -> Self {
        Self { at, client }
    }
}

/// A linked machine a token reaches, and where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpServeTokenMachine {
    /// The machine, by the name this machine calls it.
    pub machine: String,
    /// The folders it reaches there, which are that machine's paths.
    pub workspaces: GrantWorkspaces,
}

impl McpServeTokenMachine {
    pub fn new(machine: impl Into<String>, workspaces: GrantWorkspaces) -> Self {
        Self {
            machine: machine.into(),
            workspaces,
        }
    }
}

/// An MCP client, as it named itself in its `initialize` request's
/// `clientInfo`, or a request's `_meta`, such as `Claude Desktop` at
/// `1.2.0`. The client chooses both, so they label it and prove nothing.
/// Each is cut to 128 characters, without control characters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpServeClient {
    pub name: String,
    pub version: String,
}

impl McpServeClient {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
        }
    }
}

/// One webhook target, without its URL or secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpServeWebhook {
    /// Its name, which `rho mcp webhook` and a `watch` call take.
    pub name: String,
    /// Its URL's host, such as `hooks.example.com`. The rest of the URL may
    /// be a secret, so it is never returned.
    pub host: String,
    /// The tokens whose watches may post to it.
    pub tokens: Vec<String>,
    /// Its last delivery; absent until the server delivered to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_delivery: Option<McpServeDelivery>,
}

impl McpServeWebhook {
    /// Webhook `name` on `host`, for `tokens`, never delivered to.
    pub fn new(name: impl Into<String>, host: impl Into<String>, tokens: Vec<String>) -> Self {
        Self {
            name: name.into(),
            host: host.into(),
            tokens,
            last_delivery: None,
        }
    }

    /// The webhook, whose last delivery was `last_delivery`.
    pub fn with_last_delivery(self, last_delivery: Option<McpServeDelivery>) -> Self {
        Self {
            last_delivery,
            ..self
        }
    }
}

/// A webhook's last delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpServeDelivery {
    /// Unix time, in seconds.
    pub at: u64,
    /// The session whose news it carried.
    pub session: SessionId,
    pub result: McpServeDeliveryResult,
}

impl McpServeDelivery {
    pub fn new(at: u64, session: SessionId, result: McpServeDeliveryResult) -> Self {
        Self {
            at,
            session,
            result,
        }
    }
}

/// How a delivery went. Protocol minors may add results.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpServeDeliveryResult {
    /// The receiver took it, answering this HTTP status.
    #[non_exhaustive]
    Delivered { status: u16 },
    /// The server gave up on it: why, which names no URL.
    #[non_exhaustive]
    Failed { error: String },
    /// A result a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl McpServeDeliveryResult {
    /// [`Self::Delivered`], with HTTP `status`.
    pub fn delivered(status: u16) -> Self {
        Self::Delivered { status }
    }

    /// [`Self::Failed`], because of `error`.
    pub fn failed(error: impl Into<String>) -> Self {
        Self::Failed {
            error: error.into(),
        }
    }
}
