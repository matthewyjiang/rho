//! Where a daemon listens on the network itself, as `rho/daemon/status`
//! says it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The addresses a daemon was set to listen on itself, and how that goes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct NetworkStatus {
    /// Each address, in the order they were set. Empty when `problem` is
    /// that they could not be read.
    pub addresses: Vec<NetworkAddress>,
    /// What keeps every address from listening, as a person reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl NetworkStatus {
    /// A daemon set to listen on `addresses`.
    pub fn new(addresses: Vec<NetworkAddress>) -> Self {
        Self {
            addresses,
            problem: None,
        }
    }

    /// The same with `problem`, which keeps every address from listening.
    pub fn with_problem(mut self, problem: Option<String>) -> Self {
        self.problem = problem;
        self
    }
}

/// Have the daemon listen where its private listen record says now. Only a
/// client on the daemon's own machine may, as only it writes the record.
pub const DAEMON_NETWORK_APPLY: &str = "rho/daemon/network/apply";

/// Params of [`DAEMON_NETWORK_APPLY`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonNetworkApplyParams {}

/// Result of [`DAEMON_NETWORK_APPLY`], once each address new to the daemon
/// was tried.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonNetworkApplyResponse {
    pub network: NetworkStatus,
}

impl DaemonNetworkApplyResponse {
    pub fn new(network: NetworkStatus) -> Self {
        Self { network }
    }
}

/// One address a daemon was set to listen on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct NetworkAddress {
    /// The IP address and port, such as `100.101.102.103:8766`.
    pub address: String,
    /// What it was set to serve there.
    pub serves: Vec<NetworkService>,
    /// Whether it takes connections there now.
    pub listening: bool,
    /// What is wrong there, as a person reads it: why it does not listen, or
    /// for one that does, why it refuses connections or what of its settings
    /// does not apply yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl NetworkAddress {
    /// `address`, serving `serves`, without a problem.
    pub fn new(address: impl Into<String>, serves: Vec<NetworkService>, listening: bool) -> Self {
        Self {
            address: address.into(),
            serves,
            listening,
            problem: None,
        }
    }

    /// The same with `problem`.
    pub fn with_problem(mut self, problem: Option<String>) -> Self {
        self.problem = problem;
        self
    }
}

/// Something a daemon serves on an address it listens on. Protocol minors
/// may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NetworkService {
    /// The bridge: this protocol over WebSockets, for paired devices and
    /// linked machines.
    Bridge,
    /// rho's MCP server.
    Mcp,
    /// A service a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
