//! Signing a runtime's agent in from a client: Claude Code's or
//! Antigravity's own sign-in, which the daemon runs on its machine.
//!
//! [`RUNTIME_LOGIN`] answers at once with the login's id, then the daemon
//! sends that client the same notifications a provider login sends:
//! [`super::AUTH_LOGIN_PROMPT`] with the agent's link, then
//! [`super::AUTH_LOGIN_FINISHED`]. The person opens the link in any
//! browser, on any machine, and pastes the code it ends with, which the
//! client hands over with [`RUNTIME_LOGIN_CODE`]. The agent keeps the
//! sign-in; the daemon stores nothing.
//!
//! An agent may ask for the code again, as Claude Code does for an
//! incomplete one: that is another [`super::AUTH_LOGIN_PROMPT`] with the
//! same link and an instruction that says so. [`super::AUTH_LOGIN_CANCEL`]
//! stops the login, and it belongs to the connection that started it: when
//! that closes, the daemon cancels it.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AgentRuntime, ClientEnvironment, LoginId};

/// Start the sign-in of a runtime's agent. It serves `claude-cli` and
/// `antigravity`; any other runtime is [`crate::ErrorCode::InvalidParams`].
/// A runtime whose program is missing is
/// [`crate::ErrorCode::HostCallFailed`].
///
/// It needs [`ClientCapability::Answer`](super::ClientCapability::Answer),
/// and a linked machine may not make it. A daemon serves it, with
/// [`RUNTIME_LOGIN_CODE`] and [`super::RUNTIME_SIGN_IN_STATUS`], where its
/// hello names [`super::DaemonFeature::RuntimeSignIn`].
pub const RUNTIME_LOGIN: &str = "rho/runtime/login";
/// Hand the daemon the code a [`RUNTIME_LOGIN`]'s page gave the person.
pub const RUNTIME_LOGIN_CODE: &str = "rho/runtime/login_code";

/// Params of [`RUNTIME_LOGIN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeLoginParams {
    pub runtime: AgentRuntime,
    /// The asking client's environment. The daemon finds the runtime's
    /// program on its `PATH` and runs the sign-in in it, as a session that
    /// client opens runs, so that session finds the sign-in.
    pub environment: ClientEnvironment,
}

impl RuntimeLoginParams {
    /// Sign `runtime`'s agent in for sessions opened from `environment`.
    pub fn new(runtime: AgentRuntime, environment: ClientEnvironment) -> Self {
        Self {
            runtime,
            environment,
        }
    }
}

/// Result of [`RUNTIME_LOGIN`]: the sign-in started. Its prompts and its
/// end follow as notifications on this connection, never before this
/// response. A second login to a runtime with one under way, from any
/// client, is refused with [`crate::ErrorCode::LoginBusy`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeLoginResponse {
    pub login: LoginId,
}

impl RuntimeLoginResponse {
    /// Builds it from each of its fields.
    pub fn new(login: LoginId) -> Self {
        Self { login }
    }
}

/// Params of [`RUNTIME_LOGIN_CODE`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeLoginCodeParams {
    /// A login whose last [`super::AUTH_LOGIN_PROMPT`] had no code yet.
    pub login: LoginId,
    /// What the person pasted, as one line: a blank one, or one with a line
    /// break or another control character, is
    /// [`crate::ErrorCode::InvalidParams`], and the login keeps waiting.
    pub code: String,
}

impl RuntimeLoginCodeParams {
    /// Builds it from each of its fields.
    pub fn new(login: LoginId, code: impl Into<String>) -> Self {
        Self {
            login,
            code: code.into(),
        }
    }
}

/// `Debug` hides the code, which signs in whoever uses it first.
impl fmt::Debug for RuntimeLoginCodeParams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeLoginCodeParams")
            .field("login", &self.login)
            .field("code", &"[redacted]")
            .finish()
    }
}

/// Result of [`RUNTIME_LOGIN_CODE`]: the daemon took the code for the
/// agent. How that went follows as another [`super::AUTH_LOGIN_PROMPT`] or
/// as [`super::AUTH_LOGIN_FINISHED`]. An id that names no login waiting for
/// a code, one that already has its code included, is refused with
/// [`crate::ErrorCode::LoginNotFound`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeLoginCodeResponse {}

#[cfg(test)]
#[path = "runtime_login_tests.rs"]
mod tests;
