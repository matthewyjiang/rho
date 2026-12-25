//! The services of an HTTP server of its own, a bridge (`rho daemon serve
//! --http`) or an MCP server (`rho mcp serve --http`), beside a daemon that
//! can listen itself: [`super::DaemonStatusAnswer::old_services`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Note that the person was shown [`OldServices`]. A host call
/// ([`super::host`]) that needs [`super::ClientCapability::Answer`].
pub const DAEMON_SERVICE_SEEN: &str = "rho/daemon/service/seen";

/// What became of the old services on the daemon's machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct OldServices {
    /// Each service once it is settled what became of it.
    pub services: Vec<OldService>,
    /// Whether a client said it showed the person all of them
    /// ([`DAEMON_SERVICE_SEEN`]), so that no other tells them again.
    pub seen: bool,
}

impl OldServices {
    pub fn new(services: Vec<OldService>, seen: bool) -> Self {
        Self { services, seen }
    }
}

/// One old service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct OldService {
    /// What its service manager calls it, such as `rho-mcp.service`, or the
    /// command where nothing known started the server.
    pub name: String,
    /// The IP address and port it serves, or served.
    pub address: String,
    #[serde(flatten)]
    pub state: OldServiceState,
}

impl OldService {
    pub fn new(
        name: impl Into<String>,
        address: impl Into<String>,
        state: OldServiceState,
    ) -> Self {
        Self {
            name: name.into(),
            address: address.into(),
            state,
        }
    }
}

/// What became of an old service. Protocol minors may add values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
#[non_exhaustive]
pub enum OldServiceState {
    /// The daemon serves its address, and the service is gone.
    Moved,
    /// It still runs on its own.
    #[non_exhaustive]
    Left {
        /// Why, as a person reads it.
        reason: String,
    },
    /// A state a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl OldServiceState {
    pub fn left(reason: impl Into<String>) -> Self {
        Self::Left {
            reason: reason.into(),
        }
    }
}

/// Params of [`DAEMON_SERVICE_SEEN`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonServiceSeenParams {
    /// The services the person was shown, as `rho/daemon/status` had them:
    /// the daemon's list may have changed since.
    pub services: Vec<OldService>,
}

impl DaemonServiceSeenParams {
    pub fn new(services: Vec<OldService>) -> Self {
        Self { services }
    }
}

/// Result of [`DAEMON_SERVICE_SEEN`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonServiceSeenResponse {}
