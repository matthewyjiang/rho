//! Why session control has no connection to a linked machine now
//! ([`LinkUnavailable`]), as a link's state says ([`Down::unavailable`]).

use std::time::Duration;

use rho_daemon_link::version::this_rho_is_older_than;
use rho_protocol::{AwayReason, DaemonId};

use super::Down;

/// Why [`Links::link`] has no connection to a machine now. Each names the
/// machine as this one calls it.
///
/// [`Links::link`]: super::Links::link
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LinkUnavailable {
    #[error("no machine linked with this one has the id {0}")]
    NotLinked(DaemonId),
    #[error("{machine} is not connected yet; try again in a moment")]
    Connecting { machine: String },
    #[error("{machine} has not connected since this daemon started, and only it dials, as this machine knows no bridge of it")]
    NotDialed { machine: String },
    #[error("{machine} is asleep (since {})", moment(*.since))]
    Asleep { machine: String, since: u64 },
    #[error("rho stopped on {machine} (since {})", moment(*.since))]
    Stopped { machine: String, since: u64 },
    /// It said it was going away for a reason this rho doesn't know.
    #[error("{machine} went away (since {})", moment(*.since))]
    Away { machine: String, since: u64 },
    #[error("{machine} is unreachable (link down since {})", moment(*.since))]
    Unreachable { machine: String, since: u64 },
    #[error("{machine} runs rho {version}, which can't keep a link with this machine; update rho on {machine}")]
    NeedsUpdate { machine: String, version: String },
    #[error("this machine's rho can't keep a link with {machine} (rho {version}); update rho on this machine")]
    NeedsUpdateHere { machine: String, version: String },
    #[error("{machine} unlinked this machine (refused since {})", moment(*.since))]
    Unlinked { machine: String, since: u64 },
    /// This daemon has not read its links since it started, so it cannot
    /// tell whether a machine is linked with it.
    #[error("this machine's rho has not read its links since it started; try again in a moment")]
    NotReadYet,
}

/// Unix seconds `since`, for a person.
fn moment(since: u64) -> String {
    let at = std::time::UNIX_EPOCH + Duration::from_secs(since);
    humantime::format_rfc3339_seconds(at).to_string()
}

impl Down {
    /// Why there is no client of the machine this one calls `machine`.
    pub(super) fn unavailable(&self, machine: String) -> LinkUnavailable {
        match self.clone() {
            Self::Connecting => LinkUnavailable::Connecting { machine },
            Self::Asleep { since, reason } => match reason {
                AwayReason::Sleep => LinkUnavailable::Asleep { machine, since },
                AwayReason::Stopping => LinkUnavailable::Stopped { machine, since },
                _ => LinkUnavailable::Away { machine, since },
            },
            Self::Unreachable { since } => LinkUnavailable::Unreachable { machine, since },
            Self::NeedsUpdate { version } if this_rho_is_older_than(&version) => {
                LinkUnavailable::NeedsUpdateHere { machine, version }
            }
            Self::NeedsUpdate { version } => LinkUnavailable::NeedsUpdate { machine, version },
            Self::Unlinked { since } => LinkUnavailable::Unlinked { machine, since },
        }
    }
}
