//! How listening goes, for `rho/daemon/status`, which any paired device
//! reads: so it says no more of the record than each address and what it
//! serves, and nothing a credential store holds.

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{NetworkAddress, NetworkService, NetworkStatus};
use rho_providers::credentials::CredentialStore;
use tokio::sync::watch;

use super::record::{ListenAddress, Unread};

/// Why nobody of a kind is let in now, if so.
pub(super) type Refusing = watch::Receiver<Option<String>>;

/// How listening goes.
#[derive(Default)]
pub(super) struct NetworkState(Mutex<Listed>);

#[derive(Default)]
enum Listed {
    /// The daemon was not set to listen.
    #[default]
    Unset,
    /// The record does not read, for this reason, and nothing is open.
    Unread(String),
    /// The daemon was set to listen on these.
    Set {
        addresses: Vec<Arc<AddressState>>,
        /// The store the daemon's own MCP server reads, while it runs one:
        /// never part of the status.
        mcp_store: Option<Arc<dyn CredentialStore>>,
    },
}

/// Whom an address serves.
#[derive(Clone)]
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
    now: watch::Sender<Now>,
    /// `None` for one that is not served, or not yet.
    served: Option<Served>,
    /// What of its settings does not apply yet, and why.
    note: Mutex<Option<String>>,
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
    fn listed(&self) -> MutexGuard<'_, Listed> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lists `addresses` as those a record asks for. Without any, as without
    /// a record, the daemon was not set to listen.
    pub(super) fn list(
        &self,
        addresses: Vec<Arc<AddressState>>,
        mcp_store: Option<Arc<dyn CredentialStore>>,
    ) {
        *self.listed() = if addresses.is_empty() {
            Listed::Unset
        } else {
            Listed::Set {
                addresses,
                mcp_store,
            }
        };
    }

    /// Lists none, as the record does not read, for `why`.
    pub(super) fn unread(&self, why: &Unread) {
        *self.listed() = Listed::Unread(why.to_string());
    }

    /// Whether the daemon was set to listen, or may have been: a record that
    /// does not read counts.
    pub(super) fn is_set(&self) -> bool {
        !matches!(*self.listed(), Listed::Unset)
    }

    /// The status; `None` for a daemon that was not set to listen.
    pub(super) fn report(&self) -> Option<NetworkStatus> {
        match &*self.listed() {
            Listed::Unset => None,
            Listed::Unread(why) => {
                Some(NetworkStatus::new(Vec::new()).with_problem(Some(why.clone())))
            }
            Listed::Set { addresses, .. } => {
                let addresses = addresses.iter().map(|state| state.report());
                Some(NetworkStatus::new(addresses.collect()))
            }
        }
    }

    pub(super) fn mcp_store(&self) -> Option<Arc<dyn CredentialStore>> {
        match &*self.listed() {
            Listed::Set { mcp_store, .. } => mcp_store.clone(),
            Listed::Unset | Listed::Unread(_) => None,
        }
    }
}

impl AddressState {
    /// Of the address `entry` asks for, before it listens, which serves
    /// whom `served` says, if anyone yet.
    pub(super) fn new(entry: &ListenAddress, served: Option<Served>) -> Self {
        Self {
            asked: entry.address,
            serves: entry.serves.services(),
            now: watch::Sender::new(Now::Starting),
            served,
            note: Mutex::default(),
        }
    }

    /// Notes what of its settings does not apply yet, or that all do.
    pub(super) fn note(&self, note: Option<String>) {
        *self.note.lock().unwrap_or_else(PoisonError::into_inner) = note;
    }

    /// Resolves once it first listened, or could not.
    pub(super) async fn tried(&self) {
        let mut now = self.now.subscribe();
        // The sender is `self`, so it outlives this.
        let _ = now.wait_for(|now| *now != Now::Starting).await;
    }

    /// Notes that it listens, on `bound`.
    pub(super) fn listening(&self, bound: SocketAddr) {
        self.now.send_replace(Now::Listening(bound));
    }

    /// Notes that it does not listen, for `why`, and logs that unless it
    /// was so already.
    pub(super) fn down(&self, why: String) {
        self.now.send_if_modified(|now| {
            let down = Now::Down(why);
            if *now == down {
                return false;
            }
            if let Now::Down(why) = &down {
                tracing::warn!(address = %self.asked, "not listening for other machines: {why}");
            }
            *now = down;
            true
        });
    }

    /// The address now, with whom it refuses, or else what does not apply.
    fn report(&self) -> NetworkAddress {
        let (address, listening, problem) = match self.now.borrow().clone() {
            Now::Starting => (self.asked, false, None),
            Now::Listening(bound) => (bound, true, self.refusing().or_else(|| self.noted())),
            Now::Down(why) => (self.asked, false, Some(why)),
        };
        NetworkAddress::new(address.to_string(), self.serves.clone(), listening)
            .with_problem(problem)
    }

    fn noted(&self) -> Option<String> {
        self.note
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whom of those it serves the address refuses now, and why.
    fn refusing(&self) -> Option<String> {
        let served = self.served.as_ref()?;
        let why = |refusing: &Option<Refusing>| Some(refusing.as_ref()?.borrow().clone());
        let (devices, mcp_clients) = (why(&served.devices), why(&served.mcp_clients));
        let (whom, why) = match (devices, mcp_clients) {
            (Some(Some(why)), Some(None)) => ("devices", why),
            (Some(None), Some(Some(why))) => ("MCP clients", why),
            (Some(Some(why)), _) | (None, Some(Some(why))) => ("connections", why),
            (Some(None) | None, Some(None) | None) => return None,
        };
        Some(format!("refusing {whom}: {why}"))
    }
}
