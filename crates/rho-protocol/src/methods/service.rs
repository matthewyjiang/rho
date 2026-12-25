//! rho's own service on the daemon's machine, which starts rho at login and
//! after a crash: `rho daemon service on` and `off` ([`DAEMON_SERVICE_ON`],
//! [`DAEMON_SERVICE_OFF`]). Both are host calls ([`super::host`]) and need
//! [`super::ClientCapability::Answer`]. `rho/daemon/status` says whether it
//! is on ([`super::DaemonStatusAnswer::service`]), and a daemon that says so
//! serves both.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Install the service, or refresh what it holds, and turn it on.
pub const DAEMON_SERVICE_ON: &str = "rho/daemon/service/on";
/// Remove the service and stop listening on the network. Only a client on the daemon's own machine may.
pub const DAEMON_SERVICE_OFF: &str = "rho/daemon/service/off";

/// Whether a service keeps rho running on the daemon's machine. Protocol
/// minors may add values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ServiceStatus {
    /// rho starts at login and after a crash.
    On,
    /// It is not installed, or a person disabled it.
    Off,
    /// This machine or this rho home cannot have it.
    #[non_exhaustive]
    Unavailable {
        /// Why, as a person reads it.
        reason: String,
    },
    /// A state a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl ServiceStatus {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self::Unavailable {
            reason: reason.into(),
        }
    }
}

/// What turning the service on changed for when the person logs out.
/// Protocol minors may add values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AfterLogout {
    /// Nothing: rho runs on or stops as it did.
    #[default]
    Unchanged,
    /// rho now keeps running, and starts at boot.
    KeepsRunning,
    /// rho stops until the next login, and changing that needs an
    /// administrator.
    Stops,
    /// A value a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`DAEMON_SERVICE_ON`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonServiceOnParams {}

/// Result of [`DAEMON_SERVICE_ON`]: the service is on. The daemon moves into
/// it once nothing would be cut short.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonServiceOnResponse {
    pub after_logout: AfterLogout,
}

impl DaemonServiceOnResponse {
    pub fn new(after_logout: AfterLogout) -> Self {
        Self { after_logout }
    }
}

/// Params of [`DAEMON_SERVICE_OFF`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonServiceOffParams {}

/// Result of [`DAEMON_SERVICE_OFF`]: the service is off. The daemon and its
/// sessions go on, but it listens on the network no more.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonServiceOffResponse {
    /// It was set to listen for other machines or MCP clients until now.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub stopped_listening: bool,
}

impl DaemonServiceOffResponse {
    pub fn new(stopped_listening: bool) -> Self {
        Self { stopped_listening }
    }
}
