//! What rho changes of the listen record: pairing, a new MCP token,
//! `rho daemon bridge setup` and `remove`, and `rho daemon service off`.
//! Each is a plain change of the record, which its caller saves
//! ([`super::record::change`]) and has the daemon follow.

use std::net::SocketAddr;

use rho_protocol::{BridgeUrl, NetworkStatus};
use rho_providers::credentials::CredentialStoreBackend;

use super::record::{ListenAddress, ListenRecord, Serves};

/// What a person reads before why the record could not be changed.
pub(in crate::app) const NOT_CHANGED: &str =
    "could not change where this machine accepts connections";

/// Why an address could not be opened, as a person reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(in crate::app) enum NotOpened {
    #[error("another program listens on {0}")]
    Taken(SocketAddr),
    #[error("{0} is for MCP clients only; run `rho daemon bridge setup`")]
    McpOnly(SocketAddr),
}

/// Who is to connect, as the person asked who has the machine listen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum AskedFor {
    /// A device or another machine, which the person pairs or links.
    Others,
    /// An MCP client, which the person made a token for.
    Mcp,
}

/// The record in `record`, where this machine listens nowhere with its tokens
/// in the `chosen` store, or else in the one they were in before.
pub(in crate::app) fn begun(
    record: &mut Option<ListenRecord>,
    chosen: Option<CredentialStoreBackend>,
) -> &mut ListenRecord {
    let record = record.get_or_insert_default();
    if record.addresses.is_empty() {
        record.credential_store = chosen.or(record.credential_store);
    }
    record
}

/// Has the tokens stay in the store `used` where the record names none.
pub(in crate::app) fn keep_store(record: &mut Option<ListenRecord>, used: CredentialStoreBackend) {
    if let Some(record) = record {
        record.credential_store.get_or_insert(used);
    }
}

/// Has the machine listen nowhere; whether it was to. Which store the tokens
/// are in stays known, for when it listens again.
pub(in crate::app) fn clear(record: &mut Option<ListenRecord>) -> bool {
    record
        .as_mut()
        .is_some_and(|record| !std::mem::take(&mut record.addresses).is_empty())
}

/// A change of the record that can be taken back.
pub(in crate::app) struct Undo {
    before: Option<ListenRecord>,
    after: Option<ListenRecord>,
}

impl Undo {
    /// Has `change` change `record`; what takes that back.
    pub(in crate::app) fn of(
        record: &mut Option<ListenRecord>,
        change: impl FnOnce(&mut Option<ListenRecord>) -> anyhow::Result<()>,
    ) -> anyhow::Result<Self> {
        let before = record.clone();
        change(record)?;
        Ok(Self {
            before,
            after: record.clone(),
        })
    }

    /// Takes the change back, unless someone changed `record` since.
    pub(in crate::app) fn apply(self, record: &mut Option<ListenRecord>) {
        if *record == self.after {
            *record = self.before;
        }
    }
}

/// Whether the daemon takes connections on `address`, as it says in `status`;
/// or why not, where it says so.
pub(in crate::app) fn opened(
    status: &NetworkStatus,
    address: SocketAddr,
) -> Result<(), Option<String>> {
    let there = status
        .addresses
        .iter()
        .find(|there| there.address.parse() == Ok(address));
    if there.is_some_and(|there| there.listening) {
        return Ok(());
    }
    let problem = there.and_then(|there| there.problem.clone());
    Err(problem.or_else(|| status.problem.clone()))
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

    /// Whether it may serve the bridge without a person naming it. A host or
    /// origin allowed on an address for MCP clients alone may be a public
    /// proxy's, which then would lead to the bridge.
    fn may_bridge(&self) -> bool {
        self.serves.bridge() || (self.allowed_hosts.is_empty() && self.allowed_origins.is_empty())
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

/// An address that no longer serves the bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct DroppedBridge {
    pub(in crate::app) address: SocketAddr,
    /// Whether it goes on serving MCP clients.
    pub(in crate::app) mcp_stays: bool,
}

impl ListenRecord {
    /// Has the machine listen on `wanted`, by the names `hosts`, for whom it
    /// was `asked`: for everyone, unless MCP clients have an address or, with
    /// `mcp_apart`, a server of their own. One that listened nowhere also gets
    /// loopback, for its own programs, unless another program has the port
    /// there. `taken` tells whether another program has an address.
    pub(in crate::app) fn open(
        &mut self,
        wanted: SocketAddr,
        hosts: Vec<String>,
        asked: AskedFor,
        mcp_apart: bool,
        taken: impl Fn(SocketAddr) -> bool,
    ) -> Result<(), NotOpened> {
        let first = self.addresses.is_empty();
        let there = |entry: &&mut ListenAddress| entry.address == wanted;
        if let Some(there) = self.addresses.iter_mut().find(there) {
            return match asked {
                AskedFor::Mcp => Ok(()),
                AskedFor::Others if there.may_bridge() => {
                    there.bridge_too(&hosts);
                    Ok(())
                }
                AskedFor::Others => Err(NotOpened::McpOnly(wanted)),
            };
        }
        if taken(wanted) {
            return Err(NotOpened::Taken(wanted));
        }
        let mcp_alone = |entry: &ListenAddress| entry.serves == Serves::Mcp;
        let mcp_has_own = mcp_apart || self.addresses.iter().any(mcp_alone);
        let serves = match asked {
            _ if !mcp_has_own => Serves::Both,
            AskedFor::Others => Serves::Bridge,
            AskedFor::Mcp => Serves::Mcp,
        };
        self.addresses
            .push(ListenAddress::new(wanted, serves, hosts));
        let loopback = SocketAddr::from(([127, 0, 0, 1], wanted.port()));
        if first && wanted != loopback && !taken(loopback) {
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
    pub(in crate::app) fn drop_bridge(&mut self) -> Vec<DroppedBridge> {
        let bridges = self.addresses.iter().filter(|entry| entry.serves.bridge());
        let dropped = bridges.map(|entry| DroppedBridge {
            address: entry.address,
            mcp_stays: entry.serves.mcp(),
        });
        let dropped = dropped.collect();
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
