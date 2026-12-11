//! Signing an MCP server in with OAuth: the browser step a session never
//! takes on its own, started by a person from a client.
//!
//! [`MCP_LOGIN`] answers at once with the login's id, then the daemon sends
//! that client the same notifications a provider login sends
//! ([`super::AUTH_LOGIN_PROMPT`] with the authorization page to open, then
//! [`super::AUTH_LOGIN_FINISHED`]), and [`super::AUTH_LOGIN_CANCEL`] stops
//! it. The login belongs to the connection that started it: when that
//! closes, the daemon cancels it.
//!
//! The authorization server sends the browser back to a loopback redirect.
//! Without [`McpLoginParams::redirect_uri`] the daemon listens for it on
//! its own machine, so the browser must run there. A client on another
//! machine listens on its own loopback, where its browser runs, names that
//! listener in `redirect_uri`, and hands the redirect it receives to the
//! daemon with [`MCP_LOGIN_COMPLETE`]. Either way the daemon holds the
//! PKCE verifier, exchanges the code, and stores the tokens.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ClientEnvironment, LoginId};

/// Start the OAuth sign-in of server `identity` of `config.toml`'s
/// `[mcp.servers]`. The daemon discovers its authorization server,
/// registers a client unless the config names one, and sends the
/// authorization page as the login's prompt. Once the browser comes back
/// and the code is exchanged, the tokens are stored under the server's
/// identity and every loaded session not in a turn that has the server
/// starts it again. Needs capability `answer`: a sign-in acts for a
/// person. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const MCP_LOGIN: &str = "rho/mcp/login";
/// Hand the daemon the redirect a client's own listener received.
pub const MCP_LOGIN_COMPLETE: &str = "rho/mcp/login/complete";

/// Params of [`MCP_LOGIN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpLoginParams {
    /// The server, as `config.toml`'s `[mcp.servers]` names it. A plugin's
    /// server, a stdio one, and one whose config sends its own
    /// `Authorization` header are refused with
    /// [`crate::ErrorCode::InvalidParams`].
    pub identity: String,
    /// Where the browser comes back to: `http://127.0.0.1:<port>/oauth/callback`
    /// or `http://[::1]:<port>/oauth/callback`, a listener the client runs on
    /// its own machine, which hands the redirect to [`MCP_LOGIN_COMPLETE`].
    /// Absent, the daemon listens on its own loopback. Any other address is
    /// refused with [`crate::ErrorCode::InvalidParams`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_uri: Option<String>,
    /// The asking client's environment, whose credential store the tokens
    /// are saved to, as the sessions that client opens read them, and
    /// whose variables fill the server's `headers_from_env`.
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl McpLoginParams {
    /// Signs `identity` in through a listener the daemon runs.
    pub fn new(identity: impl Into<String>, environment: ClientEnvironment) -> Self {
        Self {
            identity: identity.into(),
            redirect_uri: None,
            environment,
        }
    }

    /// This login, coming back to the client's own listener at `redirect_uri`.
    pub fn with_redirect_uri(self, redirect_uri: impl Into<String>) -> Self {
        Self {
            redirect_uri: Some(redirect_uri.into()),
            ..self
        }
    }
}

/// Result of [`MCP_LOGIN`]: the login started. Its prompt and its end
/// follow as notifications on this connection, never before this response.
/// A second login to a server with one under way, from any client, is
/// refused with [`crate::ErrorCode::LoginBusy`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpLoginResponse {
    pub login: LoginId,
}

impl McpLoginResponse {
    /// Builds it from each of its fields.
    pub fn new(login: LoginId) -> Self {
        Self { login }
    }
}

/// Params of [`MCP_LOGIN_COMPLETE`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpLoginCompleteParams {
    /// A login started with a `redirect_uri`.
    pub login: LoginId,
    /// The whole URL the browser was sent back to, query included: the
    /// login's `redirect_uri` with its `code`, `state` and any `iss`.
    pub callback_url: String,
}

impl McpLoginCompleteParams {
    /// Builds it from each of its fields.
    pub fn new(login: LoginId, callback_url: impl Into<String>) -> Self {
        Self {
            login,
            callback_url: callback_url.into(),
        }
    }
}

/// `Debug` hides the URL, whose code signs in whoever exchanges it first.
impl std::fmt::Debug for McpLoginCompleteParams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpLoginCompleteParams")
            .field("login", &self.login)
            .field("callback_url", &"[redacted]")
            .finish()
    }
}

/// Result of [`MCP_LOGIN_COMPLETE`]: the daemon took the redirect and
/// exchanges its code; how that ends follows as the login's
/// [`super::AUTH_LOGIN_FINISHED`]. A redirect to another address or path
/// than the login's `redirect_uri`, or with another `state`, is refused
/// with [`crate::ErrorCode::InvalidParams`], and the login keeps waiting
/// for the right one. An id that names no login under way, a login started
/// without a `redirect_uri`, or one that already took its redirect, is
/// refused with [`crate::ErrorCode::LoginNotFound`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct McpLoginCompleteResponse {}

impl McpLoginCompleteResponse {
    /// The only value.
    pub fn new() -> Self {
        Self {}
    }
}

#[cfg(test)]
#[path = "mcp_login_tests.rs"]
mod tests;
