//! This daemon as the machine its own sessions are on.

use rho_protocol::{DaemonId, SessionAddress};

/// This daemon, as the machine its own sessions are on: its [`DaemonId`]
/// (see `identity.rs`), which names each of them by its [`SessionAddress`]
/// and tells them from another machine's. Inside the daemon, every session
/// a family, a starter, a question holder or a notice names is an address;
/// one of this daemon's sessions is one whose `machine` is this id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Here(DaemonId);

impl Here {
    /// The daemon `id`.
    pub(crate) fn new(id: DaemonId) -> Self {
        Self(id)
    }

    /// The daemon's id, the `machine` of each of its sessions' addresses.
    pub(crate) fn id(&self) -> &DaemonId {
        &self.0
    }

    /// The address of `session`, one of this daemon's.
    pub(crate) fn address(&self, session: &rho_sdk::SessionId) -> SessionAddress {
        self.at(rho_protocol::SessionId::new(session.as_str()))
    }

    /// The address of `session`, one of this daemon's, as the wire names it.
    pub(crate) fn at(&self, session: rho_protocol::SessionId) -> SessionAddress {
        SessionAddress::new(self.0.clone(), session)
    }

    /// `address`'s session, when it is one of this daemon's; `None` for
    /// another machine's, or for an id no session of this daemon's has, as
    /// an empty one.
    pub(crate) fn local(&self, address: &SessionAddress) -> Option<rho_sdk::SessionId> {
        if address.machine != self.0 {
            return None;
        }
        rho_sdk::SessionId::from_string(address.session.as_str()).ok()
    }

    /// One daemon every test shares, so the addresses tests make of one
    /// session compare equal.
    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        Self(DaemonId::new("0f0e0d0c-0b0a-4908-8706-050403020100").expect("a UUID"))
    }
}
