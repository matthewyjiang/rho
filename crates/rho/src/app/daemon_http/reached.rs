//! Where devices and other machines reach a bridge that no setup installed
//! a service for: the one the daemon runs itself, where its listen record
//! says (`app::daemon_listen`), or one a person started by hand
//! (`docs/bridge.md`, By hand). Each says where it listens as it does
//! ([`bridge_store`]), so an address counts only while it is open.

use std::{
    net::{IpAddr, SocketAddr, TcpListener},
    path::Path,
};

use rho_protocol::BridgeUrl;
use rho_providers::credentials::CredentialStoreBackend;

use super::{bridge_store, server::ws_url, setup_service::PairWith};
use crate::app::daemon_listen::record::{self, ListenAddress, ListenRecord};

/// Where others reach this machine's bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reached {
    At(PairWith),
    /// The record has it listen here, but it does not now.
    NotNow(SocketAddr),
    Nowhere,
}

impl ListenAddress {
    /// Whether it serves the bridge to other machines: off loopback, or on
    /// it behind a proxy, which it names.
    pub(super) fn bridges_others(&self) -> bool {
        self.serves.bridge()
            && (!self.address.ip().to_canonical().is_loopback()
                || self.url.is_some()
                || !self.allowed_hosts.is_empty())
    }

    /// Whether a socket at `bound` is this one's: port 0 is any port.
    fn is_at(&self, bound: SocketAddr) -> bool {
        self.address.ip() == bound.ip()
            && (self.address.port() == 0 || self.address.port() == bound.port())
    }

    /// Where devices are told to reach it, listening at `bound`.
    fn told(&self, bound: SocketAddr) -> anyhow::Result<BridgeUrl> {
        self.url.clone().map_or_else(|| ws_url(bound), Ok)
    }
}

/// Where others reach the bridge of `rho_home`. Blocking.
pub(crate) fn reached(rho_home: &Path) -> anyhow::Result<Reached> {
    let record = record::read(&crate::daemon::state_dir(rho_home))?.unwrap_or_default();
    find(&record, &listening(rho_home)?, is_taken)
}

/// Where this machine's own programs reach the bridge of `rho_home`, as
/// through an ssh tunnel to it: as [`reached`], but only one the record has,
/// on loopback too. Blocking.
pub(super) fn reached_from_here(rho_home: &Path) -> anyhow::Result<Reached> {
    let record = record::read(&crate::daemon::state_dir(rho_home))?.unwrap_or_default();
    recorded(&record, &listening(rho_home)?, |entry| {
        entry.serves.bridge()
    })
}

/// [`reached`], by the listen `record` and the addresses a bridge is
/// `listening` on. `open` tells whether something does listen on an address.
fn find(
    record: &ListenRecord,
    listening: &[SocketAddr],
    open: impl Fn(SocketAddr) -> bool,
) -> anyhow::Result<Reached> {
    let ours = recorded(record, listening, ListenAddress::bridges_others)?;
    if matches!(ours, Reached::At(_)) {
        return Ok(ours);
    }
    // By hand. One on loopback serves this machine alone, or a proxy nobody
    // named. One that ended stays recorded, and its pid may be another
    // program's by now.
    let by_hand = listening.iter().find(|bound| {
        !bound.ip().to_canonical().is_loopback()
            && !record.addresses.iter().any(|entry| entry.is_at(**bound))
            && open(**bound)
    });
    if let Some(&listen) = by_hand {
        let url = ws_url(listen)?;
        return Ok(Reached::At(PairWith { url, listen }));
    }
    Ok(ours)
}

/// Where the bridge is, of the addresses `record` has that `count`.
fn recorded(
    record: &ListenRecord,
    listening: &[SocketAddr],
    count: impl Fn(&ListenAddress) -> bool,
) -> anyhow::Result<Reached> {
    let ours = || record.addresses.iter().filter(|entry| count(entry));
    for entry in ours() {
        if let Some(&listen) = listening.iter().find(|bound| entry.is_at(**bound)) {
            // The socket outlives an address that went, as with Tailscale.
            if has_address(listen.ip()) {
                let url = entry.told(listen)?;
                return Ok(Reached::At(PairWith { url, listen }));
            }
        }
    }
    Ok(ours()
        .next()
        .map_or(Reached::Nowhere, |entry| Reached::NotNow(entry.address)))
}

/// Whether a bridge of `rho_home` that runs now is open to this machine's own
/// programs alone, as where only MCP clients on it asked for one. One that
/// runs apart from the daemon counts as open to others wherever it listens:
/// only its proxy would know. Blocking.
pub(crate) fn only_from_here(rho_home: &Path) -> anyhow::Result<bool> {
    let Some(running) = bridge_store::running_on(rho_home)? else {
        return Ok(false);
    };
    let daemon = std::process::id();
    let open: Vec<_> = running.running().collect();
    // One recorded where the daemon listens ended: both can't.
    let ours = |address| {
        let mut open = open.iter();
        open.any(|there| there.pid == daemon && there.address == address)
    };
    let apart = running.earlier.is_some()
        || (open.iter())
            .any(|there| there.pid != daemon && !ours(there.address) && is_taken(there.address));
    Ok(!apart && !matches!(reached(rho_home)?, Reached::At(_)))
}

/// The store devices' tokens are in, as the bridge that runs says; `None`
/// while none does. Blocking.
pub(crate) fn token_store(rho_home: &Path) -> anyhow::Result<Option<CredentialStoreBackend>> {
    Ok(bridge_store::running_on(rho_home)?.map(|running| running.backend))
}

/// Where the bridges of `rho_home` that run listen.
fn listening(rho_home: &Path) -> anyhow::Result<Vec<SocketAddr>> {
    let running = bridge_store::running_on(rho_home)?;
    Ok(running
        .iter()
        .flat_map(bridge_store::Recorded::running)
        .map(|listener| listener.address)
        .collect())
}

/// Whether this machine has `ip`, which it loses as when its overlay is
/// disconnected or gives it another.
pub(crate) fn has_address(ip: IpAddr) -> bool {
    !TcpListener::bind(SocketAddr::new(ip, 0))
        .is_err_and(|error| error.kind() == std::io::ErrorKind::AddrNotAvailable)
}

/// Whether another program listens on `address`, or this one.
pub(crate) fn is_taken(address: SocketAddr) -> bool {
    TcpListener::bind(address).is_err_and(|error| error.kind() == std::io::ErrorKind::AddrInUse)
}

/// Why devices cannot pair here now, though the record has the bridge
/// listen on `address`, as a person on the machine `this` reads it.
pub(crate) fn not_now(this: &str, address: SocketAddr) -> String {
    if has_address(address.ip()) {
        format!("{this} can't accept connections at {address}: see `rho daemon status`")
    } else {
        no_longer_has(this, &address.ip().to_string())
    }
}

/// That the machine `this` lost the `address` its bridge listens on.
pub(crate) fn no_longer_has(this: &str, address: &str) -> String {
    format!("{this} no longer has {address}; reconnect Tailscale or NetBird")
}

/// That nothing on this machine was set to accept connections.
pub(crate) const NOT_SET: &str =
    "this machine doesn't accept connections yet; run `rho machines pair`";

#[cfg(test)]
#[path = "reached_tests.rs"]
mod tests;
