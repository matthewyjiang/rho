//! How a linked machine is while the two keep no connection ([`Down`]),
//! and how a failed dial changes that.

use rho_protocol::{AwayReason, LinkState};

use crate::app::mesh::dial::DialFailed;

/// How a linked machine is while the two keep no connection it may use:
/// none at all, or one whose machine said it is going away
/// (`Conn::usable`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Down {
    /// The two have not connected since this daemon started or the link's
    /// bridge changed, and no dial has failed since.
    Connecting,
    /// Said at `since` it was going away, as `reason` says: quiet since,
    /// or about to be, over a connection that lasts until it goes.
    Asleep { since: u64, reason: AwayReason },
    /// Quiet since `since`.
    Unreachable { since: u64 },
    /// Its rho, of `version`, can't keep a link.
    NeedsUpdate { version: String },
    /// Its bridge refused the link's token since `since`: it unlinked this
    /// machine.
    Unlinked { since: u64 },
}

impl Down {
    /// How it is once a dial failed, as `failed` says, at `now`, having
    /// been as `self` says: since when it went quiet, it said it was going
    /// away, or its bridge first refused this machine stays as it was.
    pub(super) fn after(&self, failed: &DialFailed, now: u64) -> Self {
        match (failed, self) {
            // Stays asleep while dials fail, as it said it would be.
            // A bridge that went silent is as unreachable as one that
            // can't be reached.
            (
                DialFailed::Unreachable(_) | DialFailed::Stalled { .. },
                Self::Asleep { since, reason },
            ) => Self::Asleep {
                since: *since,
                reason: *reason,
            },
            (
                DialFailed::Unreachable(_) | DialFailed::Stalled { .. },
                Self::Unreachable { since },
            ) => Self::Unreachable { since: *since },
            (DialFailed::Unreachable(_) | DialFailed::Stalled { .. }, _) => {
                Self::Unreachable { since: now }
            }
            (DialFailed::Refused, Self::Unlinked { since }) => Self::Unlinked { since: *since },
            (DialFailed::Refused, _) => Self::Unlinked { since: now },
            (DialFailed::Outdated { version }, _) => Self::NeedsUpdate {
                version: version
                    .clone()
                    .unwrap_or_else(|| "from before rho kept links up".to_owned()),
            },
        }
    }

    /// How `rho/mesh/list` shows it.
    pub(super) fn state(&self) -> LinkState {
        match self.clone() {
            Self::Connecting => LinkState::Connecting,
            Self::Asleep { since, reason } => LinkState::Asleep { since, reason },
            Self::Unreachable { since } => LinkState::Unreachable { since },
            Self::NeedsUpdate { version } => LinkState::NeedsUpdate { version },
            Self::Unlinked { since } => LinkState::Unlinked { since },
        }
    }
}
