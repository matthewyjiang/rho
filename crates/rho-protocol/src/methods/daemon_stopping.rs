//! What a daemon tells its clients as it closes their connections, and how
//! long they then try to reach it again.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Notification: the daemon is closing every connection, and what it does
/// next ([`DaemonStoppingParams`]). A daemon that names
/// [`super::DaemonFeature::StoppingNotice`] sends it on every connection whose
/// hello it accepted.
pub const DAEMON_STOPPING: &str = "rho/daemon/stopping";

/// How long a client told [`DaemonEnding::Restart`] or
/// [`DaemonEnding::Upgrade`] keeps trying to connect again, without
/// starting a daemon, in seconds. After [`DaemonEnding::Replace`] it waits
/// as long, and may then start one. The number belongs to the version of
/// this crate a client is built with, not to the daemon it talks to.
//
// The measurements behind it are at `DAEMON_RESTART_TIMEOUT` in rho's
// `daemon/client.rs`; docs/protocol.md repeats the number.
pub const DAEMON_RESTART_TIMEOUT_SECS: u64 = 20;

/// Params of the [`DAEMON_STOPPING`] notification, the last notification on
/// a connection the daemon closes: every session's
/// [`super::SESSION_DETACHED`] comes before it, and only the answers to
/// requests the daemon already read may follow it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonStoppingParams {
    /// What the daemon does once its connections are closed.
    pub ending: DaemonEnding,
}

impl DaemonStoppingParams {
    /// The notice of a daemon that ends as `ending`.
    pub fn new(ending: DaemonEnding) -> Self {
        Self { ending }
    }
}

/// What a daemon does once it closed its connections. Protocol minors may
/// add endings, and fields to [`Self::Upgrade`], which
/// [`Self::upgrade`] builds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DaemonEnding {
    /// It exits, as for [`super::DAEMON_STOP`] or a signal. No daemon answers on
    /// its endpoint until something starts one, which a client that must
    /// not start a daemon the user stopped leaves to the user.
    Stop,
    /// It re-executes its executable in place, as for [`super::DAEMON_RESTART`],
    /// and answers on the same endpoint again: connect again. Where the
    /// platform keeps the endpoint across a restart, as on Unix, a connect
    /// waits until the restarted daemon answers; where it does not, as on
    /// Windows, retry connecting, without starting a daemon, until one
    /// answers. It had not found that executable replaced, though one
    /// replaced since the daemon last checked may run all the same. A
    /// restart that cannot re-execute ends as a stop, so a client that
    /// connects again may find no daemon.
    Restart,
    /// It re-executes in place, as [`Self::Restart`] does, an executable
    /// that was replaced and reports `version` ([`super::PendingUpgrade`]): an
    /// upgrade it began once idle, or a restart while that upgrade waited.
    #[non_exhaustive]
    Upgrade {
        /// The rho version the replacement reported.
        version: String,
    },
    /// It exits for a client that has another daemon, possibly of another
    /// version, take its place ([`super::DAEMON_REPLACE`]): that client starts it
    /// at once, or leaves it to the next client that connects, as an update
    /// that installed the new version at another path does. Retry
    /// connecting, without starting a daemon, as after a restart where the
    /// endpoint closes, so the client that asked starts the one it means
    /// to; a client that starts daemons may start one once none answered.
    Replace,
    /// An ending a newer daemon sends that this crate does not know: treat
    /// it as [`Self::Stop`] that may be followed by a daemon something else
    /// starts.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl DaemonEnding {
    /// [`Self::Upgrade`] into the replacement that reported `version`.
    pub fn upgrade(version: impl Into<String>) -> Self {
        Self::Upgrade {
            version: version.into(),
        }
    }
}
