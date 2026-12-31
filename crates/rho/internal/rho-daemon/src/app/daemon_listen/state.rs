//! How listening goes, for `rho/daemon/status`, which any paired device
//! reads: so it says no more of the record than each address and what it
//! serves, and nothing a credential store holds.

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use rho_protocol::{NetworkAddress, NetworkService, NetworkStatus};
use rho_providers::credentials::CredentialStore;
use tokio::sync::watch;

use super::record::ListenRecord;

/// Why nobody of a kind is let in now, if so.
pub(super) type Refusing = watch::Receiver<Option<String>>;

/// How listening goes on the addresses the record names by now, if it does.
pub(in crate::app) type NetworkNow = watch::Receiver<Option<Arc<NetworkState>>>;

/// How listening goes.
pub(in crate::app) struct NetworkState {
    pub(super) addresses: Vec<Arc<AddressState>>,
    /// What keeps every address from listening, known from the start.
    pub(super) problem: Option<String>,
    /// Set once the addresses are served.
    served: OnceLock<Served>,
    /// The store the daemon's own MCP server reads, where it runs one: never
    /// part of the status.
    mcp_store: OnceLock<Arc<dyn CredentialStore>>,
}

/// Whom the addresses serve.
pub(super) struct Served {
    /// Why every paired device is refused; `None` without a bridge.
    pub(super) devices: Option<Refusing>,
    /// Why every MCP client is refused; `None` without an MCP server.
    pub(super) mcp_clients: Option<Refusing>,
}

/// How one address does.
pub(super) struct AddressState {
    pub(super) asked: SocketAddr,
    serves: Vec<NetworkService>,
    now: Mutex<Now>,
}

/// What an address does now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Now {
    Starting,
    /// It takes connections at the address it was bound to.
    Listening(SocketAddr),
    /// It does not, for this reason.
    Down(String),
}

impl NetworkState {
    /// Of the addresses `record` asks for, before any listens, or of none
    /// for `problem`.
    pub(super) fn new(record: Option<&ListenRecord>, problem: Option<String>) -> Self {
        let addresses = record.into_iter().flat_map(|record| &record.addresses);
        Self {
            addresses: addresses
                .map(|entry| {
                    Arc::new(AddressState {
                        asked: entry.address,
                        serves: entry.serves.services(),
                        now: Mutex::new(Now::Starting),
                    })
                })
                .collect(),
            problem,
            served: OnceLock::new(),
            mcp_store: OnceLock::new(),
        }
    }

    /// Notes the store the daemon's own MCP server reads, once.
    pub(super) fn mcp_reads(&self, store: Arc<dyn CredentialStore>) {
        let _ = self.mcp_store.set(store);
    }

    /// Notes whom the addresses serve, once.
    pub(super) fn serves(&self, served: Served) {
        let _ = self.served.set(served);
    }

    pub(in crate::app) fn report(&self) -> NetworkStatus {
        let addresses = self.addresses.iter();
        NetworkStatus::new(
            addresses
                .map(|state| state.report(self.served.get()))
                .collect(),
        )
        .with_problem(self.problem.clone())
    }

    /// The store the daemon's own MCP server reads its tokens, webhooks and
    /// remotes from; `None` where it runs none.
    pub(in crate::app) fn mcp_store(&self) -> Option<Arc<dyn CredentialStore>> {
        self.mcp_store.get().cloned()
    }
}

impl AddressState {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that it listens, on `bound`.
    pub(super) fn listening(&self, bound: SocketAddr) {
        *self.now() = Now::Listening(bound);
    }

    /// Notes that it does not listen, for `why`, and logs that unless it
    /// was so already.
    pub(super) fn down(&self, why: String) {
        let mut now = self.now();
        let down = Now::Down(why);
        if *now != down {
            if let Now::Down(why) = &down {
                tracing::warn!(target: "rho_coding_agent::app::daemon_listen::state", address = %self.asked, "not listening for other machines: {why}");
            }
            *now = down;
        }
    }

    /// The address now, with whom of those it is `served` to it refuses.
    fn report(&self, served: Option<&Served>) -> NetworkAddress {
        let (address, listening, problem) = match self.now().clone() {
            Now::Starting => (self.asked, false, None),
            Now::Listening(bound) => (bound, true, served.and_then(|to| self.refusing(to))),
            Now::Down(why) => (self.asked, false, Some(why)),
        };
        NetworkAddress::new(address.to_string(), self.serves.clone(), listening)
            .with_problem(problem)
    }

    /// Whom of those it is `served` to the address refuses now, and why.
    fn refusing(&self, served: &Served) -> Option<String> {
        let why = |service, refusing: &Option<Refusing>| {
            let refusing = refusing
                .as_ref()
                .filter(|_| self.serves.contains(&service))?;
            Some(refusing.borrow().clone())
        };
        let devices = why(NetworkService::Bridge, &served.devices);
        let mcp_clients = why(NetworkService::Mcp, &served.mcp_clients);
        let (whom, why) = match (devices, mcp_clients) {
            (Some(Some(why)), Some(None)) => ("devices", why),
            (Some(None), Some(Some(why))) => ("MCP clients", why),
            (Some(Some(why)), _) | (None, Some(Some(why))) => ("connections", why),
            (Some(None) | None, Some(None) | None) => return None,
        };
        Some(format!("refusing {whom}: {why}"))
    }
}
