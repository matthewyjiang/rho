//! The commands this machine owes a linked machine, which the outbox keeps
//! until that machine answers ([`super::outbox::Outbox::command`]): what
//! each is, which rho takes it, and how it is sent.

use std::{collections::BTreeSet, time::Duration};

use rho_protocol::{
    methods::MeshUnlinkPeer, Client, ClientError, DaemonFeature, DaemonIdentity,
    MeshUnlinkPeerParams,
};
use serde::{Deserialize, Serialize};

use super::supervisor::TELL_TIMEOUT;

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
    /// Unlink `machine`, which this machine removed from every machine
    /// (`rho/mesh/unlink_peer`).
    UnlinkPeer { machine: DaemonIdentity },
}

impl PeerCommand {
    /// Whether a machine whose rho names `features` takes it.
    pub(super) fn taken_by(&self, features: &BTreeSet<DaemonFeature>) -> bool {
        match self {
            Self::UnlinkPeer { .. } => features.contains(&DaemonFeature::JoinOnce),
        }
    }

    /// Sends it over `client`: `Ok` once the machine answered that it
    /// did it.
    pub(super) async fn send(&self, client: &Client) -> Result<(), ClientError> {
        match self {
            Self::UnlinkPeer { machine } => client
                .request::<MeshUnlinkPeer>(&MeshUnlinkPeerParams::new(machine.id.clone()))
                .await
                .map(drop),
        }
    }
}
