//! What the daemon says of itself ([`super::DAEMON_STATUS`]).

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{CredentialStoreStatus, ProtocolVersion};

/// Params of [`super::DAEMON_STATUS`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StatusParams {}

/// Result of [`super::DAEMON_STATUS`].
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

/// What a [`super::DAEMON_STATUS`] answer carries: [`DaemonStatus`], flat, and
/// what that struct cannot take in a protocol minor. A client that reads
/// only [`DaemonStatus`] ignores the rest; one that reads this type asks
/// with [`super::StatusAnswered`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add clients, network, service, old_services and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
///
/// `DaemonStatus` has only public fields and is not `#[non_exhaustive]`, so
/// a field is a major change. Until then the schema publishes
/// [`super::DAEMON_STATUS`]'s result as this type.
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
    /// Which daemon answered, as [`super::HelloAnswer::identity`] says. Absent from
    /// a daemon that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients, network, service, old_services and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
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
    /// NEXT_MAJOR(rho-protocol): add clients, network, service, old_services and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    ///
    /// [`DaemonStatus`] cannot take a field in a minor, so this travels here
    /// until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<super::NetworkStatus>,
    /// Whether a service keeps rho running on the daemon's machine. Absent
    /// from a daemon that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients, network, service, old_services and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    ///
    /// [`DaemonStatus`] cannot take a field in a minor, so this travels here
    /// until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<super::ServiceStatus>,
    /// The services of a bridge or an MCP server of its own, beside this
    /// daemon, and what became of them. Absent until the daemon looked, a
    /// minute or two after it started, from one that cannot have rho's
    /// service, and from one that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients, network, service, old_services and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    ///
    /// [`DaemonStatus`] cannot take a field in a minor, so this travels here
    /// until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_services: Option<super::OldServices>,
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
            old_services: None,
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
