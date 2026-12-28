//! The connection handshake and the daemon's own status, stop, and restart.

use std::{collections::BTreeSet, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::DaemonFeature;
use crate::{BuildId, BuildSkew, CredentialStoreStatus, ProtocolVersion};

/// Handshake. Must be the first request on every connection.
pub const HELLO: &str = "rho/hello";
/// Report the daemon's identity, uptime, and load.
pub const DAEMON_STATUS: &str = "rho/daemon/status";
/// Acknowledge, then shut the daemon down gracefully.
pub const DAEMON_STOP: &str = "rho/daemon/stop";
/// Acknowledge, then re-execute the daemon in place, interrupting the turns
/// under way.
pub const DAEMON_RESTART: &str = "rho/daemon/restart";
/// Acknowledge, then stop the daemon for a client that has another daemon
/// take its place, as [`DAEMON_STOP`] does but telling every client
/// [`super::DaemonEnding::Replace`].
pub const DAEMON_REPLACE: &str = "rho/daemon/replace";

/// Who is connecting. Logged by the daemon; never used for authorization,
/// which goes by [`ClientRole`] and [`ClientCapability`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClientInfo {
    /// Frontend name, for example `rho-cli` or `rho-ui`.
    pub name: String,
    /// Frontend version.
    pub version: String,
}

/// What a connection is for, which bounds the capabilities it may declare.
/// The daemon reads it, so it has no `Unknown`: a role this daemon does not
/// know is [`crate::ErrorCode::InvalidParams`].
///
/// A role is declared, not proven: the socket is private to the daemon's
/// user, and any process of that user may declare any role. It keeps a
/// well-behaved client to its part, so an agent's session-control client
/// cannot answer the approvals of the sessions it drives; it is not a
/// sandbox for a process that can open the socket itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClientRole {
    /// A person's frontend, such as the terminal UI, `rho attach`, an ACP
    /// host's `rho acp`, or a `rho` command. It may declare any capability.
    Frontend,
    /// An agent's session control: `rho mcp serve` and the `sessions` tool,
    /// which start, prompt, and watch sessions for a model. It may not
    /// declare [`ClientCapability::Answer`]: a turn that asks waits for a
    /// person.
    Agent,
}

/// Something a connection declares it does, which the daemon then lets it
/// do. A method that needs a capability the connection did not declare is
/// refused with [`crate::ErrorCode::CapabilityRequired`]. The daemon reads
/// it, so it has no `Unknown`.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ClientCapability {
    /// Answer a session's open requests, its approvals and questions, and
    /// hold their timeouts: [`super::SESSION_ANSWER`] and
    /// [`super::SESSION_HOLD`]. Acting on a surface it shows needs it too:
    /// [`super::SESSION_SURFACE_ACTION`], and so does writing a config
    /// table, which can send a provider's saved key to a new `base_url`:
    /// [`super::CONFIG_TABLE_SET`].
    Answer,
}

/// What a client says of itself in [`HELLO`]: who it is, what it is for,
/// and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientHello {
    pub client: ClientInfo,
    pub role: ClientRole,
    pub capabilities: BTreeSet<ClientCapability>,
}

impl ClientHello {
    /// A person's frontend that answers their sessions' requests.
    pub fn frontend(client: ClientInfo) -> Self {
        Self {
            client,
            role: ClientRole::Frontend,
            capabilities: BTreeSet::from([ClientCapability::Answer]),
        }
    }

    /// A person's command that answers no session's requests, such as
    /// `rho daemon status`.
    pub fn command(client: ClientInfo) -> Self {
        Self {
            client,
            role: ClientRole::Frontend,
            capabilities: BTreeSet::new(),
        }
    }

    /// An agent's session control.
    pub fn agent(client: ClientInfo) -> Self {
        Self {
            client,
            role: ClientRole::Agent,
            capabilities: BTreeSet::new(),
        }
    }
}

/// Params of [`HELLO`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HelloParams {
    /// The protocol the client speaks.
    pub protocol: ProtocolVersion,
    pub client: ClientInfo,
    /// What the connection is for. It holds for the connection's life.
    pub role: ClientRole,
    /// What the connection does, each of which its role must allow; one it
    /// does not is [`crate::ErrorCode::InvalidParams`], and the hello is
    /// refused.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub capabilities: BTreeSet<ClientCapability>,
    /// Which wire the client speaks. One other than the daemon's gets
    /// [`HelloResponse::skew`]. A client not built from `rho-protocol` has
    /// no build id, sends none, and hears nothing about builds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<BuildId>,
}

/// The running daemon process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonInfo {
    /// The daemon's rho version.
    pub version: String,
    pub pid: u32,
    /// Which wire the daemon speaks.
    pub build: BuildId,
}

/// Result of [`HELLO`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HelloResponse {
    /// The protocol the daemon speaks, which is compatible with the
    /// client's.
    pub protocol: ProtocolVersion,
    pub daemon: DaemonInfo,
    /// Set when the hello named another build than the daemon's: requests
    /// may fail, and this says what restarting the daemon would cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skew: Option<BuildSkew>,
}

/// What a [`HELLO`] answer carries: [`HelloResponse`], flat, and what that
/// struct cannot take in a protocol minor. A client that reads only
/// [`HelloResponse`] ignores the rest; [`crate::Client::daemon_features`]
/// names what the daemon it connected to said.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add features, compression, host_info and a required identity to HelloResponse and remove HelloAnswer, HelloAnswered, Client::daemon_features, Client::host_info and Client::daemon_identity.
///
/// `HelloResponse` has only public fields and is not `#[non_exhaustive]`,
/// so a field is a major change. Until then the schema publishes
/// [`HELLO`]'s result as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HelloAnswer {
    #[serde(flatten)]
    pub response: HelloResponse,
    /// What the daemon does that one of an earlier release may not; a
    /// client relies on one only once the daemon names it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub features: BTreeSet<DaemonFeature>,
    /// How the daemon compresses every message it sends after this answer,
    /// one the hello offered ([`super::HelloQuery::compression`]); absent,
    /// it sends them as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<super::Compression>,
    /// What [`super::HOST_INFO`] answers, when the hello asked for it
    /// ([`super::HelloQuery::host_info`]) and may make host calls. Absent
    /// otherwise, from a daemon that predates it, or when the machine could
    /// not be read: then ask [`super::HOST_INFO`], which says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_info: Option<super::HostInfo>,
    /// Which daemon answered: its stable id and its machine's name. Absent
    /// from a daemon that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add features, compression, host_info and a required identity to HelloResponse and remove HelloAnswer, HelloAnswered, Client::daemon_features, Client::host_info and Client::daemon_identity.
    ///
    /// [`HelloResponse`] cannot take a field in a minor, and its `daemon`
    /// key is the process ([`DaemonInfo`]), so the identity travels here,
    /// optional, until then. [`crate::serve_connection`] fills it from
    /// [`crate::Service::identity`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<super::DaemonIdentity>,
}

impl HelloAnswer {
    /// `response`, from a daemon that does `features`, compressing nothing.
    pub fn new(response: HelloResponse, features: BTreeSet<DaemonFeature>) -> Self {
        Self {
            response,
            features,
            compression: None,
            host_info: None,
            identity: None,
        }
    }

    /// Compresses what follows the answer with `compression`.
    pub fn with_compression(mut self, compression: super::Compression) -> Self {
        self.compression = Some(compression);
        self
    }
}

/// Params of [`DAEMON_STATUS`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StatusParams {}

/// Result of [`DAEMON_STATUS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonStatus {
    pub pid: u32,
    /// The daemon's rho version.
    pub version: String,
    pub protocol: ProtocolVersion,
    /// Unix time, in seconds, when the daemon started.
    pub started_at: u64,
    pub uptime_secs: u64,
    /// Jobs with a turn in progress: [`crate::JobState::Running`] or
    /// [`crate::JobState::WaitingForInput`].
    pub jobs: u64,
    /// How many things stopping or restarting the daemon would interrupt:
    /// the jobs counted in `jobs`, logins, runtime installs
    /// ([`super::RUNTIME_INSTALL`]) and guest pack installs
    /// ([`super::GUEST_INSTALL`]) under way, sessions being opened, and
    /// sessions with work of their own, such as a background process. Zero
    /// is what the daemon waits for before it upgrades in place.
    pub in_progress: u64,
    /// The socket the daemon listens on.
    pub socket: PathBuf,
    /// The credential store the daemon keeps provider credentials in, what
    /// chose it, and whether the daemon can reach it.
    pub credential_store: CredentialStoreStatus,
    /// Set once the daemon's executable was replaced: the daemon re-executes
    /// the new one in place as soon as nothing would be cut short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade: Option<PendingUpgrade>,
}

/// What a [`DAEMON_STATUS`] answer carries: [`DaemonStatus`], flat, and
/// what that struct cannot take in a protocol minor. A client that reads
/// only [`DaemonStatus`] ignores the rest; one that reads this type asks
/// with [`super::StatusAnswered`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add clients, network, service and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
///
/// `DaemonStatus` has only public fields and is not `#[non_exhaustive]`, so
/// a field is a major change. Until then the schema publishes
/// [`DAEMON_STATUS`]'s result as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonStatusAnswer {
    #[serde(flatten)]
    pub status: DaemonStatus,
    /// How many other connections the daemon accepted a hello from and
    /// that have not left, the asking one not counted: the clients a stop
    /// or restart would disconnect, as [`crate::RestartCost::clients`] counts
    /// them. Absent from a daemon that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clients: Option<u64>,
    /// Which daemon answered, as [`HelloAnswer::identity`] says. Absent from
    /// a daemon that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients, network, service and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    ///
    /// [`DaemonStatus`] cannot take a field in a minor, so the identity
    /// travels here, optional, until then. [`crate::serve_connection`]
    /// fills it from [`crate::Service::identity`] when
    /// [`crate::Service::answer_status`] left it empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<super::DaemonIdentity>,
    /// Where the daemon itself listens for other machines. Absent from a
    /// daemon that was not set to, whose bridge and MCP server, if any, are
    /// processes of their own, and from one that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients, network, service and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    ///
    /// [`DaemonStatus`] cannot take a field in a minor, so this travels here
    /// until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<super::NetworkStatus>,
    /// Whether a service starts the daemon again after a reboot or a stop.
    /// Absent where the daemon can't tell, as for a service a person wrote or
    /// one that keeps another rho home's daemon running, and from a daemon
    /// that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients, network, service and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    ///
    /// [`DaemonStatus`] cannot take a field in a minor, so this travels here
    /// until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<ServiceState>,
}

/// The service `rho daemon service on` installs, which keeps the daemon
/// running. That command puts every state but [`Self::On`] right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ServiceState {
    /// It starts the daemon at login or boot, and again within a minute of a
    /// stop.
    On,
    /// There is none, or it is disabled: the daemon runs until it stops, and
    /// starts once a client on its machine needs it.
    Off,
    /// It starts a rho that is gone, as after an update that installed rho
    /// at another path.
    ProgramGone,
    /// An earlier rho's, which runs that rho's bridge and not the daemon.
    EarlierBridge,
    /// A state a newer daemon sends that this crate does not know: show
    /// nothing.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl DaemonStatusAnswer {
    /// `status`, with `clients` other connections when the daemon counts
    /// them.
    pub fn new(status: DaemonStatus, clients: Option<u64>) -> Self {
        Self {
            status,
            clients,
            identity: None,
            network: None,
            service: None,
        }
    }
}

/// A replaced executable the daemon re-executes once it is idle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PendingUpgrade {
    /// The rho version the replacement reports.
    pub version: String,
    /// How many things the upgrade waits for, counted as
    /// [`DaemonStatus::in_progress`] counts them.
    pub waiting_for: u64,
}

/// Params of [`DAEMON_STOP`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StopParams {}

/// Result of [`DAEMON_STOP`]: the daemon has begun shutting down. It finishes
/// in-flight responses, closes connections, each told
/// [`super::DaemonEnding::Stop`] ([`super::DAEMON_STOPPING`]), interrupts running turns,
/// and exits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StopResponse {}

/// Params of [`DAEMON_RESTART`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RestartParams {}

/// Result of [`DAEMON_RESTART`]: the daemon has begun restarting. It detaches
/// every attached client as [`crate::DetachReason::Restarting`], finishes
/// in-flight responses, closes connections, each told how it restarts
/// ([`super::DAEMON_STOPPING`]), records the turns it interrupts
/// as interrupted, and re-executes its executable as the same process. A
/// client that connects meanwhile waits until the restarted daemon answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RestartResponse {}

/// Params of [`DAEMON_REPLACE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ReplaceParams {}

/// Result of [`DAEMON_REPLACE`]: the daemon has begun stopping, as for
/// [`DAEMON_STOP`], telling each connection [`super::DaemonEnding::Replace`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ReplaceResponse {}

#[cfg(test)]
#[path = "daemon_tests.rs"]
mod tests;
