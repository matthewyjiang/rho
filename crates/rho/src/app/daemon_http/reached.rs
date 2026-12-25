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
use crate::app::daemon_listen::record::{self, ListenAddress, ListenRecord, Serves};

/// Where others reach this machine's bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reached {
    At(PairWith),
    /// The record has it listen here, but it does not now.
    NotNow(SocketAddr),
    Nowhere,
}

/// Who reaches a bridge that listens now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Audience {
    /// Other machines.
    Others,
    /// Programs on this machine alone.
    ThisMachine,
}

impl ListenAddress {
    /// Whether it serves the bridge to other machines: off loopback, or on
    /// it behind a proxy, which it names.
    pub(super) fn bridges_others(&self) -> bool {
        self.serves_bridge()
            && (!self.address.ip().to_canonical().is_loopback()
                || self.url.is_some()
                || !self.allowed_hosts.is_empty())
    }

    pub(in crate::app) fn serves_bridge(&self) -> bool {
        match self.serves {
            Serves::Bridge | Serves::Both => true,
            Serves::Mcp => false,
        }
    }

    pub(in crate::app) fn serves_mcp(&self) -> bool {
        match self.serves {
            Serves::Mcp | Serves::Both => true,
            Serves::Bridge => false,
        }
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
    find(&record, &listening(rho_home)?)
}

/// [`reached`], by the listen `record` and the addresses a bridge is
/// `listening` on.
fn find(record: &ListenRecord, listening: &[SocketAddr]) -> anyhow::Result<Reached> {
    let ours = || {
        record
            .addresses
            .iter()
            .filter(|entry| entry.bridges_others())
    };
    for entry in ours() {
        if let Some(&listen) = listening.iter().find(|bound| entry.is_at(**bound)) {
            // The socket outlives an address that went, as with Tailscale.
            if has_address(listen.ip()) {
                let url = entry.told(listen)?;
                return Ok(Reached::At(PairWith { url, listen }));
            }
        }
    }
    // By hand. One on loopback serves this machine alone, or a proxy nobody
    // named.
    let by_hand = listening.iter().find(|bound| {
        !bound.ip().to_canonical().is_loopback()
            && !record.addresses.iter().any(|entry| entry.is_at(**bound))
    });
    if let Some(&listen) = by_hand {
        let url = ws_url(listen)?;
        return Ok(Reached::At(PairWith { url, listen }));
    }
    Ok(ours()
        .next()
        .map_or(Reached::Nowhere, |entry| Reached::NotNow(entry.address)))
}

/// Who reaches the bridges of `rho_home` that run now; `None` while none
/// does. One that runs apart from the daemon counts as reached by others
/// wherever it listens: only its proxy would know. Blocking.
pub(crate) fn audience(rho_home: &Path) -> anyhow::Result<Option<Audience>> {
    let Some(running) = bridge_store::running_on(rho_home)? else {
        return Ok(None);
    };
    let daemon = std::process::id();
    let record = record::read(&crate::daemon::state_dir(rho_home))?.unwrap_or_default();
    let others = running.earlier.is_some()
        || running.running().any(|listener| {
            listener.pid != daemon
                || !listener.address.ip().to_canonical().is_loopback()
                || record
                    .addresses
                    .iter()
                    .any(|entry| entry.bridges_others() && entry.is_at(listener.address))
        });
    Ok(Some(if others {
        Audience::Others
    } else {
        Audience::ThisMachine
    }))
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
