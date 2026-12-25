//! What rho changes of the listen record: pairing, a new MCP token,
//! `rho daemon bridge setup` and `remove`, and `rho daemon service off`.
//! Each is a plain change of the record, which its caller saves
//! ([`super::record::change`]) and has the daemon follow.

use std::{io, net::SocketAddr};

use rho_protocol::BridgeUrl;
use rho_providers::credentials::CredentialStoreBackend;

use super::record::{ListenAddress, ListenRecord, Serves};

/// What a person reads before why the record could not be changed.
pub(in crate::app) const NOT_CHANGED: &str =
    "could not change where this machine accepts connections";

/// Another program has the port.
#[derive(Debug, thiserror::Error)]
#[error("another program listens on {0}")]
pub(in crate::app) struct Taken(pub(in crate::app) SocketAddr);

/// The record in `record`, a new one where this machine listens nowhere, which
/// then keeps its tokens in the `chosen` store.
pub(in crate::app) fn begun(
    record: &mut Option<ListenRecord>,
    chosen: Option<CredentialStoreBackend>,
) -> &mut ListenRecord {
    let record = record.get_or_insert_default();
    if record.addresses.is_empty() {
        record.credential_store = chosen;
    }
    record
}

/// Has the machine listen nowhere; whether it was to.
pub(in crate::app) fn clear(record: &mut Option<ListenRecord>) -> bool {
    record
        .take()
        .is_some_and(|record| !record.addresses.is_empty())
}

/// Undoes a change that left `after`, unless someone changed it since.
pub(in crate::app) fn put_back(
    record: &mut Option<ListenRecord>,
    after: &ListenRecord,
    before: Option<ListenRecord>,
) {
    if record.as_ref() == Some(after) {
        *record = before;
    }
}

impl ListenAddress {
    fn new(address: SocketAddr, serves: Serves, allowed_hosts: Vec<String>) -> Self {
        Self {
            address,
            serves,
            url: None,
            allowed_hosts,
            allowed_origins: Vec::new(),
            environment: None,
        }
    }

    /// Has it serve the bridge too, by the names `hosts` as well.
    fn bridge_too(&mut self, hosts: &[String]) {
        self.serves = match self.serves {
            Serves::Bridge => Serves::Bridge,
            Serves::Mcp | Serves::Both => Serves::Both,
        };
        for host in hosts {
            if !self.allowed_hosts.contains(host) {
                self.allowed_hosts.push(host.clone());
            }
        }
    }
}

impl ListenRecord {
    /// Has the machine take devices, linked machines and, unless `mcp_apart`
    /// or an address of their own is for them, MCP clients on `wanted`, by the
    /// names `hosts`. One that listened nowhere also gets loopback, for its
    /// own programs, unless another program has the port there. `free` tells
    /// whether an address can be listened on.
    pub(in crate::app) fn open(
        &mut self,
        wanted: SocketAddr,
        hosts: Vec<String>,
        mcp_apart: bool,
        free: impl Fn(SocketAddr) -> io::Result<()>,
    ) -> Result<(), Taken> {
        let in_use = |address| {
            free(address).is_err_and(|error: io::Error| error.kind() == io::ErrorKind::AddrInUse)
        };
        let first = self.addresses.is_empty();
        let there = |entry: &&mut ListenAddress| entry.address == wanted;
        // A person asked for it there, so also where only MCP clients came.
        if let Some(there) = self.addresses.iter_mut().find(there) {
            there.bridge_too(&hosts);
            return Ok(());
        }
        if in_use(wanted) {
            return Err(Taken(wanted));
        }
        let mcp_alone = |entry: &ListenAddress| entry.serves == Serves::Mcp;
        let serves = if mcp_apart || self.addresses.iter().any(mcp_alone) {
            Serves::Bridge
        } else {
            Serves::Both
        };
        self.addresses
            .push(ListenAddress::new(wanted, serves, hosts));
        let loopback = SocketAddr::from(([127, 0, 0, 1], wanted.port()));
        if first && wanted != loopback && !in_use(loopback) {
            self.addresses
                .push(ListenAddress::new(loopback, serves, Vec::new()));
        }
        Ok(())
    }

    /// Has it serve the bridge on `listen` alone, by the names `hosts`, told
    /// to devices as `url` where that is another. What an address serves MCP
    /// clients stays.
    pub(in crate::app) fn move_bridge(
        &mut self,
        listen: SocketAddr,
        hosts: &[String],
        url: Option<BridgeUrl>,
    ) {
        let is_there = |entry: &ListenAddress| entry.address == listen;
        self.drop_bridge();
        let at = self.addresses.iter().position(is_there);
        let at = at.unwrap_or_else(|| {
            let new = ListenAddress::new(listen, Serves::Bridge, Vec::new());
            self.addresses.push(new);
            self.addresses.len() - 1
        });
        let there = &mut self.addresses[at];
        there.bridge_too(hosts);
        there.url = url;
    }

    /// Has it no longer serve the bridge; where it did.
    pub(in crate::app) fn drop_bridge(&mut self) -> Vec<SocketAddr> {
        let bridges = self.addresses.iter().filter(|entry| entry.serves.bridge());
        let dropped = bridges.map(|entry| entry.address).collect();
        self.addresses.retain(|entry| entry.serves.mcp());
        for entry in &mut self.addresses {
            entry.serves = Serves::Mcp;
            entry.url = None;
        }
        dropped
    }

    /// Has each address that serves the bridge serve MCP clients too.
    pub(in crate::app) fn serve_mcp_beside_bridge(&mut self) {
        for entry in &mut self.addresses {
            if entry.serves.bridge() {
                entry.serves = Serves::Both;
            }
        }
    }
}

#[cfg(test)]
#[path = "changes_tests.rs"]
mod tests;
