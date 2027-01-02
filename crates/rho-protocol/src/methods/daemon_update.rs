//! A person's frontend updating the rho on the daemon's machine
//! ([`DAEMON_UPDATE`]) as `rho update` would, and moving the daemon onto
//! it. A daemon that serves it names
//! [`super::DaemonFeature::DaemonUpdate`]. [`DAEMON_UPDATE_CHECK`] asks,
//! as `rho update --check` would, whether there is a newer rho to update
//! to, installing nothing; a daemon that serves it names
//! [`super::DaemonFeature::DaemonUpdateCheck`].
//!
//! [`DAEMON_UPDATE`] answers at once with the stream of the updater's
//! output, which the client reads while the update runs, and
//! [`DAEMON_UPDATE_RESULT`] answers once it is over with what it did. The
//! daemon moves onto the new rho only after that answer, so the client
//! hears it before the connection closes, or once the connection that
//! asked closes without asking.
//!
//! All three are host calls ([`super::host`]): they need
//! [`super::ClientCapability::Answer`], and the daemon logs them with who
//! made them, never the updater's output. Besides [`super::DAEMON_RESTART`]
//! and the stream reads, they are what a daemon serves on a connection whose
//! hello it refused for its version, when that hello came from a person's
//! frontend declaring `answer` ([`crate::RefusedConnection`]): an older
//! daemon is when an update is needed. So their params and answers, as the
//! handshake's, only ever gain optional fields and open-enum values; CI
//! holds them to that.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{HostPath, HostStreamId};

/// Start updating rho on the daemon's machine.
pub const DAEMON_UPDATE: &str = "rho/daemon/update";
/// Wait for the update to end, then move the daemon onto the new rho.
pub const DAEMON_UPDATE_RESULT: &str = "rho/daemon/update/result";
/// Look up whether a newer rho is available, and how it would install.
pub const DAEMON_UPDATE_CHECK: &str = "rho/daemon/update/check";

/// Params of [`DAEMON_UPDATE_CHECK`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonUpdateCheckParams {
    /// Looks up what switching this machine to these releases would
    /// install, which going back to [`ReleaseChannel::Stable`] may be an
    /// older rho. Absent, the releases it follows. Send it only to a daemon
    /// that names [`super::DaemonFeature::ReleaseChannels`]: an earlier one
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<ReleaseChannel>,
}

impl DaemonUpdateCheckParams {
    /// Asks what switching to `channel` would install.
    pub fn switching_to(channel: ReleaseChannel) -> Self {
        Self {
            channel: Some(channel),
        }
    }
}

/// Which releases a machine's rho updates to. Protocol minors may add
/// values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReleaseChannel {
    Stable,
    /// The newest release, betas included.
    Beta,
    /// A value this crate does not know. A daemon asked for it answers
    /// [`crate::ErrorCode::InvalidParams`].
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Result of [`DAEMON_UPDATE_CHECK`]: what `rho update --check --json`
/// prints on the daemon's machine, in its field names, for the rho the
/// daemon runs. A failed lookup, of the latest release or of how rho was
/// installed, or a `command` it cannot resolve, gets
/// [`crate::ErrorCode::HostCallFailed`] saying why. Protocol minors may add
/// optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonUpdateCheck {
    /// The rho version the daemon runs.
    pub current: String,
    /// The latest release's version.
    pub latest: String,
    /// An update would install `latest`: it is newer than `current`, or the
    /// check asked for a switch back from a beta to
    /// [`ReleaseChannel::Stable`].
    pub update_available: bool,
    /// How rho was installed there, which says how it updates.
    pub method: UpdateMethod,
    /// The command that installs `latest` for `method`, as `rho update`
    /// names it; with `needs_terminal`, a person runs it at a terminal
    /// there. Absent without an update, where `rho update --check --json`
    /// prints `null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Only a person at a terminal can install an update, as when the
    /// package manager asks for `sudo`'s password: [`DAEMON_UPDATE`] would
    /// answer [`UpdateOutcome::NeedsTerminal`] rather than install it.
    pub needs_terminal: bool,
    /// The releases `latest` is the newest of: the ones asked for, or the
    /// ones the machine follows. [`ReleaseChannel::Stable`] to a check that
    /// asked for another means rho was installed with a `method` that has
    /// only Stable. Absent from a daemon that does not name
    /// [`super::DaemonFeature::ReleaseChannels`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<ReleaseChannel>,
}

impl DaemonUpdateCheck {
    /// The check, of the releases of `channel`.
    pub fn with_channel(self, channel: ReleaseChannel) -> Self {
        Self {
            channel: Some(channel),
            ..self
        }
    }

    /// A daemon running rho `current`, installed by `method`, with nothing
    /// newer than it: the latest release is `latest`.
    pub fn up_to_date(
        current: impl Into<String>,
        latest: impl Into<String>,
        method: UpdateMethod,
        needs_terminal: bool,
    ) -> Self {
        Self {
            current: current.into(),
            latest: latest.into(),
            update_available: false,
            method,
            command: None,
            needs_terminal,
            channel: None,
        }
    }

    /// A daemon running rho `current`, installed by `method`, which
    /// `command` updates to the newer `latest`.
    pub fn available(
        current: impl Into<String>,
        latest: impl Into<String>,
        method: UpdateMethod,
        command: impl Into<String>,
        needs_terminal: bool,
    ) -> Self {
        Self {
            current: current.into(),
            latest: latest.into(),
            update_available: true,
            method,
            command: Some(command.into()),
            needs_terminal,
            channel: None,
        }
    }
}

/// Params of [`DAEMON_UPDATE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonUpdateParams {
    /// When the daemon moves onto the rho it installed.
    #[serde(default, skip_serializing_if = "UpdateRestart::is_when_idle")]
    pub restart: UpdateRestart,
    /// Switches the machine to these releases: installs the newest of them,
    /// which going back to [`ReleaseChannel::Stable`] may be an older rho,
    /// then follows them. Stable is saved before it is installed, so a
    /// failed switch back follows it too; the beta once it is installed, or
    /// at once with nothing to install unattended. Absent, the update
    /// follows the releases the machine does. Send it only to a daemon that
    /// names [`super::DaemonFeature::ReleaseChannels`]: an earlier one
    /// ignores it and updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<ReleaseChannel>,
}

impl DaemonUpdateParams {
    pub fn new(restart: UpdateRestart) -> Self {
        Self {
            restart,
            channel: None,
        }
    }

    /// The update, switching the machine to the releases of `channel`.
    pub fn switching_to(self, channel: ReleaseChannel) -> Self {
        Self {
            channel: Some(channel),
            ..self
        }
    }
}

/// When [`DAEMON_UPDATE`] moves the daemon onto the rho it installed.
/// Protocol minors may add values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UpdateRestart {
    /// Once nothing is in progress, as the daemon follows a rho installed
    /// over it anyway: no turn, job or login is interrupted.
    #[default]
    WhenIdle,
    /// As soon as the update has answered, as [`super::DAEMON_RESTART`]
    /// does, interrupting the turns under way.
    Now,
    /// A value a newer client names that this daemon does not know; it
    /// answers [`crate::ErrorCode::InvalidParams`].
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl UpdateRestart {
    fn is_when_idle(&self) -> bool {
        *self == Self::WhenIdle
    }
}

/// Result of [`DAEMON_UPDATE`]: the update has started. Only one runs at a
/// time; another call meanwhile gets [`crate::ErrorCode::HostCallFailed`]
/// saying who asked for the one under way. Protocol minors may add fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonUpdateResponse {
    /// What the updater prints, as it prints it, which names the update to
    /// [`DAEMON_UPDATE_RESULT`]. Output past what the stream holds unread
    /// is dropped rather than holding the update up, and the stream then
    /// ends [`super::HostStreamEnd::Truncated`].
    pub progress: HostStreamId,
    /// The rho version the daemon runs.
    pub from: String,
}

impl DaemonUpdateResponse {
    pub fn new(progress: HostStreamId, from: impl Into<String>) -> Self {
        Self {
            progress,
            from: from.into(),
        }
    }
}

/// Params of [`DAEMON_UPDATE_RESULT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonUpdateResultParams {
    /// The update, by the stream [`DAEMON_UPDATE`] answered on this
    /// connection; another gets [`crate::ErrorCode::InvalidParams`].
    pub progress: HostStreamId,
}

impl DaemonUpdateResultParams {
    pub fn new(progress: HostStreamId) -> Self {
        Self { progress }
    }
}

/// Result of [`DAEMON_UPDATE_RESULT`], which answers once the update is
/// over. A failed update gets an error whose message says why, for people,
/// with the end of what the updater printed, and the daemon keeps running
/// the rho it ran. Protocol minors may add fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonUpdateResult {
    pub outcome: UpdateOutcome,
}

impl DaemonUpdateResult {
    pub fn new(outcome: UpdateOutcome) -> Self {
        Self { outcome }
    }
}

/// What an update did. Protocol minors may add outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum UpdateOutcome {
    /// The daemon runs the latest rho already; nothing changed.
    UpToDate,
    /// The latest rho is installed, and runs as `rho --version` says.
    #[non_exhaustive]
    Installed {
        /// The version installed.
        to: String,
        method: UpdateMethod,
        restart: UpdateRestarting,
    },
    /// Only a person at a terminal can update this rho, as when its package
    /// manager asks for `sudo`'s password: they run `command` there.
    #[non_exhaustive]
    NeedsTerminal {
        /// The latest version.
        latest: String,
        command: String,
    },
    /// An outcome a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl UpdateOutcome {
    /// [`Self::Installed`]: rho `to`, installed by `method`, after which the
    /// daemon does as `restart` says.
    pub fn installed(
        to: impl Into<String>,
        method: UpdateMethod,
        restart: UpdateRestarting,
    ) -> Self {
        Self::Installed {
            to: to.into(),
            method,
            restart,
        }
    }

    /// [`Self::NeedsTerminal`]: a person runs `command` to install `latest`.
    pub fn needs_terminal(latest: impl Into<String>, command: impl Into<String>) -> Self {
        Self::NeedsTerminal {
            latest: latest.into(),
            command: command.into(),
        }
    }
}

/// What the daemon does after [`UpdateOutcome::Installed`]. Protocol minors
/// may add values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum UpdateRestarting {
    /// It restarts onto the new rho once it has answered, and closes the
    /// connection; one it accepted the hello of hears
    /// [`super::DAEMON_STOPPING`] first, where the daemon names
    /// [`super::DaemonFeature::StoppingNotice`].
    Now,
    /// It restarts once the `waiting_for` things in progress finish, as
    /// [`super::DAEMON_STATUS`]'s `upgrade` reports.
    #[non_exhaustive]
    WhenIdle { waiting_for: u64 },
    /// The new rho is installed at another path than the daemon's own,
    /// `at`, as mise and Scoop install it: this daemon stops rather than
    /// restarts ([`super::DaemonEnding::Replace`]), and the next client
    /// starts the new rho. It stops once the `waiting_for` things in
    /// progress finish, when the update asked
    /// [`UpdateRestart::WhenIdle`] and some are; at once otherwise.
    #[non_exhaustive]
    Replaced {
        at: HostPath,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waiting_for: Option<u64>,
    },
    /// A value a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl UpdateRestarting {
    /// [`Self::WhenIdle`], once `waiting_for` things in progress finish.
    pub fn when_idle(waiting_for: u64) -> Self {
        Self::WhenIdle { waiting_for }
    }

    /// [`Self::Replaced`]: rho is now `at`, and this daemon stops once
    /// `waiting_for` things finish, or at once when `None`.
    pub fn replaced(at: HostPath, waiting_for: Option<u64>) -> Self {
        Self::Replaced { at, waiting_for }
    }
}

/// How rho was installed, which says how it updates, named as
/// `rho update --check --json` names it. Protocol minors may add methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum UpdateMethod {
    Cargo,
    Mise,
    Pacman,
    Dnf,
    Scoop,
    ScoopGlobal,
    /// rho's install script, or its archive on Windows.
    Script,
    /// A method a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
