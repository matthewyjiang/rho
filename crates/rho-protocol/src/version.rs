//! Protocol versioning and the handshake compatibility rule.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A protocol version. Within a major, or a minor of major 0, each rho
/// release only adds to the protocol of the one before: optional fields,
/// methods, error codes, and values of open enums. From major 1 on,
/// additions raise the minor.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub struct ProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

/// The protocol this crate speaks. Major 0 peers need equal versions, so
/// during the 4.0 betas (#3536) the minor rises by one whenever a beta
/// removes what the last one had, and an addition leaves it. Rho 4.0 speaks
/// 4.0, and from there an addition raises the minor and parts nobody.
pub const PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::new(0, 2);

impl ProtocolVersion {
    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }

    /// Two sides can talk iff their majors match and, in major 0, their
    /// minors do too, so an addition leaves [`PROTOCOL_VERSION`] as it is
    /// there. Each side ignores fields it does not know and checks
    /// `capabilities` for optional features, so from major 1 on minors never
    /// block a connection.
    pub const fn is_compatible_with(self, other: Self) -> bool {
        self.major == other.major && (self.major > 0 || self.minor == other.minor)
    }
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.major, self.minor)
    }
}

/// Which side of an incompatible pair has to change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VersionFix {
    /// The running daemon is older than the client. Replacing it with the
    /// client's version lets them talk; [`VersionMismatch::restart`] says
    /// what that costs.
    RestartDaemon,
    /// The client is older than the daemon. Update the client, or restart
    /// one that was updated while it ran.
    UpdateClient,
}

/// What restarting the daemon would cost, as of the moment the daemon
/// counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct RestartCost {
    /// How many things the restart would interrupt, counted as
    /// [`crate::DaemonStatus::in_progress`] counts them.
    pub in_progress: u64,
    /// How many other clients are connected, which the restart disconnects.
    /// They speak the daemon's protocol, so each needs updating or
    /// restarting before it can use a newer daemon.
    pub clients: u64,
}

impl RestartCost {
    /// Whether the restart would interrupt nothing and disconnect no one.
    pub const fn is_free(self) -> bool {
        self.in_progress == 0 && self.clients == 0
    }
}

/// What the restart interrupts and whom it disconnects, as a clause that
/// follows "which interrupts".
impl fmt::Display for RestartCost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            in_progress,
            clients,
        } = self;
        match in_progress {
            0 => formatter.write_str("nothing"),
            count => write!(
                formatter,
                "{count} in progress (jobs, logins, or background work)"
            ),
        }?;
        match clients {
            0 => Ok(()),
            1 => formatter.write_str(" and disconnects 1 other client"),
            count => write!(formatter, " and disconnects {count} other clients"),
        }
    }
}

/// An accepted handshake from a client of another build than the daemon's
/// ([`crate::BuildId`]). The two speak one protocol version, but their wires
/// may differ, so a request may fail. The daemon sends it as
/// [`crate::HelloResponse::skew`]; its `Display` is the notice for users.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct BuildSkew {
    /// What restarting the daemon, which replaces it with the client's
    /// build, would cost as the daemon accepted the client. That client is
    /// not one of the clients it counts.
    pub restart: RestartCost,
}

impl fmt::Display for BuildSkew {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "rho daemon runs a different build than this client, so requests may fail; \
             restart this client if it is the older one, or run `rho daemon restart` to \
             replace the daemon, which interrupts {}",
            self.restart
        )
    }
}

/// An incompatible handshake. The daemon sends this as the `data` of a
/// [`crate::ErrorCode::VersionMismatch`] error; its `Display` is the
/// actionable message for users.
///
/// Both sides must read this whatever their versions, so it only ever gains
/// optional fields, also in a new major; CI holds it to that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct VersionMismatch {
    pub daemon: ProtocolVersion,
    pub client: ProtocolVersion,
    pub fix: VersionFix,
    /// What restarting the daemon would cost. The daemon sends it with
    /// [`VersionFix::RestartDaemon`], so a client can say so before anyone
    /// restarts it, and can tell a daemon nobody is using.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<RestartCost>,
}

/// The `data` of a [`crate::ErrorCode::VersionMismatch`] error:
/// [`VersionMismatch`], flat, and what that struct cannot take in a protocol
/// minor. A client that reads only [`VersionMismatch`] ignores the rest.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add connection to VersionMismatch and remove VersionRefusal.
///
/// `VersionMismatch` has only public fields and is not `#[non_exhaustive]`,
/// so a field is a major change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct VersionRefusal {
    #[serde(flatten)]
    pub mismatch: VersionMismatch,
    /// What the refused connection still serves, when the hello came from a
    /// person's frontend declaring [`crate::ClientCapability::Answer`]: so it
    /// can update or restart an older daemon, or put a newer one on its own
    /// release channel, without a console. Absent, the connection serves nothing
    /// before a hello the daemon accepts, as from a daemon that predates
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<RefusedConnection>,
}

impl VersionRefusal {
    /// `mismatch`, on a connection that still serves `connection`.
    pub fn new(mismatch: VersionMismatch, connection: Option<RefusedConnection>) -> Self {
        Self {
            mismatch,
            connection,
        }
    }
}

impl fmt::Display for VersionRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.mismatch.fmt(formatter)
    }
}

/// What a connection whose hello was refused for its version still serves
/// ([`VersionRefusal::connection`]), besides another hello. A daemon serves
/// these methods there in shapes that only ever gain optional fields, so a
/// client of any version can make them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RefusedConnection {
    /// It serves [`crate::methods::DAEMON_UPDATE`], and the stream reads
    /// and closes of the progress that opens.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub update: bool,
    /// It serves [`crate::methods::DAEMON_RESTART`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restart: bool,
    /// It serves [`crate::methods::DAEMON_UPDATE_CHECK`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub update_check: bool,
    /// Its update and its check take a [`crate::methods::ReleaseChannel`],
    /// as [`crate::DaemonFeature::ReleaseChannels`] says of an accepted one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub release_channels: bool,
}

impl RefusedConnection {
    /// A connection that serves [`crate::methods::DAEMON_UPDATE`] if
    /// `update`, and [`crate::methods::DAEMON_RESTART`] if `restart`.
    pub fn new(update: bool, restart: bool) -> Self {
        Self {
            update,
            restart,
            update_check: false,
            release_channels: false,
        }
    }

    /// The connection, serving [`crate::methods::DAEMON_UPDATE_CHECK`] if
    /// `update_check`.
    pub fn with_update_check(self, update_check: bool) -> Self {
        Self {
            update_check,
            ..self
        }
    }

    /// The connection, taking a [`crate::methods::ReleaseChannel`] if
    /// `release_channels`.
    pub fn with_release_channels(self, release_channels: bool) -> Self {
        Self {
            release_channels,
            ..self
        }
    }
}

impl VersionMismatch {
    /// The mismatch between a daemon and a client, or `None` when they are
    /// compatible. The older side is the one to change.
    pub fn between(daemon: ProtocolVersion, client: ProtocolVersion) -> Option<Self> {
        if daemon.is_compatible_with(client) {
            return None;
        }
        let fix = if daemon < client {
            VersionFix::RestartDaemon
        } else {
            VersionFix::UpdateClient
        };
        Some(Self {
            daemon,
            client,
            fix,
            restart: None,
        })
    }

    /// Whether the daemon refused a client newer than itself and reported
    /// that restarting it is free, so the client may replace it with a
    /// daemon of its own version: that interrupts nothing and disconnects
    /// no one (#1776). A daemon that does not say what a restart costs is
    /// in use.
    pub fn is_unused_older_daemon(&self) -> bool {
        matches!(
            self,
            Self {
                fix: VersionFix::RestartDaemon,
                restart: Some(cost),
                ..
            } if cost.is_free()
        )
    }
}

impl fmt::Display for VersionMismatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            daemon,
            client,
            fix,
            restart,
        } = self;
        match fix {
            VersionFix::RestartDaemon => {
                write!(
                    formatter,
                    "rho daemon speaks protocol {daemon}, older than this client's {client}; \
                     run `rho daemon restart` to replace it, which interrupts "
                )?;
                match restart {
                    Some(restart) => write!(formatter, "{restart}"),
                    None => formatter.write_str("its work in progress"),
                }
            }
            VersionFix::UpdateClient => write!(
                formatter,
                "rho daemon speaks protocol {daemon}, newer than this client's {client}; \
                 update this client, or restart it if it was updated while running"
            ),
        }
    }
}

#[cfg(test)]
#[path = "version_tests.rs"]
mod tests;
