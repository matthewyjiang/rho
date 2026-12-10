//! The commands this machine owes a linked machine, which the outbox keeps
//! until that machine answers ([`super::outbox::Outbox::command`]): what
//! each is, which rho takes it, how it is sent, and when a later link
//! makes it moot.

use std::{
    collections::{BTreeSet, HashMap},
    time::Duration,
};

use rho_protocol::{
    methods::MeshUnlinkPeer, Client, ClientError, DaemonFeature, DaemonId, DaemonIdentity,
    MeshUnlinkPeerParams,
};
use serde::{Deserialize, Serialize};

use super::{
    store::{LinkId, LinkRecord},
    supervisor::{unix_now, TELL_TIMEOUT},
};

/// The longest a command waits for the far machine to answer before it is
/// sent again.
//
// The far machine first tells the machine it unlinks, over its own link,
// waiting at most TELL_TIMEOUT, then saves its links as a notice is saved,
// which the outbox's SEND_TIMEOUT (also 10 s) bounds.
pub(super) const COMMAND_TIMEOUT: Duration = Duration::from_secs(2 * TELL_TIMEOUT.as_secs());

/// A command this machine owes a linked machine, which changes nothing
/// sent twice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum PeerCommand {
    /// Unlink `machine`, which this machine removed from every machine at
    /// `removed_at`, Unix seconds by this machine's clock, unlinking here
    /// its link `link` ([`super::store::LinkRecord::link_id`])
    /// (`rho/mesh/unlink_peer`). A link made with it since, here or there,
    /// is a new one, which the removal does not reach.
    UnlinkPeer {
        machine: DaemonIdentity,
        removed_at: u64,
        link: LinkId,
    },
}

impl PeerCommand {
    /// The command to unlink the machine of `link`, which this machine
    /// removes from every machine now, unlinking `link` here.
    pub(crate) fn removal(link: &LinkRecord) -> Self {
        Self::UnlinkPeer {
            machine: link.peer.clone(),
            removed_at: unix_now(),
            link: link.link_id(),
        }
    }

    /// Whether a machine whose rho names `features` takes it.
    pub(super) fn taken_by(&self, features: &BTreeSet<DaemonFeature>) -> bool {
        match self {
            Self::UnlinkPeer { .. } => features.contains(&DaemonFeature::JoinOnce),
        }
    }

    /// Whether it stands for the same command as `other`, so a machine is
    /// owed only the later of the two.
    pub(super) fn same_as(&self, other: &Self) -> bool {
        // A new variant adds its own arm, and `_ => false` for a pair of
        // two kinds.
        match (self, other) {
            (
                Self::UnlinkPeer { machine, .. },
                Self::UnlinkPeer {
                    machine: other_machine,
                    ..
                },
            ) => machine.id == other_machine.id,
        }
    }

    /// Whether this machine took it back by linking again since, as
    /// `links` names the link it keeps with each machine linked here now
    /// ([`super::store::LinkRecord::link_id`]): a link with the machine
    /// removed other than the one removed.
    pub(super) fn taken_back(&self, links: &HashMap<DaemonId, LinkId>) -> bool {
        match self {
            Self::UnlinkPeer { machine, link, .. } => {
                links.get(&machine.id).is_some_and(|linked| linked != link)
            }
        }
    }

    /// Sends it over `client`: `Ok` once the machine answered that it did
    /// it.
    pub(super) async fn send(&self, client: &Client) -> Result<(), ClientError> {
        let now = unix_now();
        match self {
            Self::UnlinkPeer {
                machine,
                removed_at,
                ..
            } => {
                let asked = MeshUnlinkPeerParams::new(
                    machine.id.clone(),
                    /*removed_secs_ago*/ now.saturating_sub(*removed_at),
                );
                client.request::<MeshUnlinkPeer>(&asked).await.map(drop)
            }
        }
    }
}
