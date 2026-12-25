//! The daemon listening on the network itself, on the addresses a private
//! record names ([`record`]), in place of a bridge and an MCP server of
//! processes of their own ([`services`]).
//!
//! Each address has a task ([`address`]) that binds it, or takes over the
//! socket the daemon this one restarted from listened on, and serves it until
//! the daemon stops serving. An address that cannot be listened on, as one of
//! a VPN that is not up yet, is tried again until it can, and a broken one is
//! listened on anew; neither touches the others or the daemon's own socket.
//! `rho/daemon/status` says how each does.
//!
//! The record can change while the daemon runs ([`NetworkHandle::apply`]).
//! What did not change stays as it is, connections included.

mod address;
mod hosted;
mod network;
pub(in crate::app) mod record;
mod recorded;
mod services;
mod state;
pub(crate) mod status_text;

use std::{
    net::TcpListener,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rho_protocol::NetworkStatus;
use rho_providers::credentials::{CredentialStore, CredentialStoreBackend};

use self::{
    network::Network,
    record::ListenRecord,
    recorded::RecordedAddresses,
    services::Services,
    state::{AddressState, NetworkState},
};
use crate::daemon::{DaemonPaths, Pipes, Shutdown};

/// How long after an address could not be listened on it is tried again.
//
// Trying 8 addresses the machine does not have cost 20 ms of CPU a minute
// at this interval (one Linux machine), so it can be as short as a person
// bringing a VPN up would want.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// How long a stopping daemon waits for the requests under way on the
/// addresses it listened on, and to take back its record of them, and then as
/// long again at most for the webhook watches to be given up, beside its
/// sessions' own wait.
//
// A pairing, the slowest of them, took 10 ms at most with the file store and
// 38 ms with gnome-keyring (50 each, one Linux machine), and none of 240
// sent as the daemon restarted ran into this. It runs beside the sessions'
// own 10 s, so it makes no restart longer that has a turn to save.
// Taking the record back took 4 ms at most (200 times, the same machine).
// Giving the watches up waits for one write of a small file at most, and only
// after the requests, which may still change a watch.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// How long an address that was taken away keeps the connections it has a
/// request under way on, from when the change that took it away was applied.
/// One of them may have asked for that change, whose answer goes out first.
//
// The same requests as a stop waits for. A device's asks are answered through
// the daemon's own connection, which gives each write `CLOSE_GRACE`, as long.
const ANSWER_TIMEOUT: Duration = CLOSE_TIMEOUT;

/// How long a change waits for the addresses new to it to be tried, and then
/// to take back the record of those it took away. Both go on after that.
//
// Trying one is a bind and a write of the same record that a stop waits for.
const TRY_TIMEOUT: Duration = CLOSE_TIMEOUT;

/// Said on each address that uses a credential store or MCP server's settings
/// from before the record changed, as one that stayed as it was still does.
const WAITS: &str =
    "a changed credential store or MCP setting applies only after `rho daemon restart`";

/// The daemon stops serving, so it no longer changes where it listens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the daemon is stopping; where it listens was not changed")]
pub(in crate::app) struct Stopping;

/// Where the daemon listens on the network, which every daemon has, also one
/// that was not set to.
#[derive(Clone)]
pub(in crate::app) struct NetworkHandle(Arc<Shared>);

struct Shared {
    state_dir: PathBuf,
    shutdown: Shutdown,
    state: NetworkState,
    recorded: RecordedAddresses,
    /// Held by the change under way.
    network: tokio::sync::Mutex<Network>,
    /// Held while [`NetworkHandle::change`] writes the record.
    writing: Arc<Mutex<()>>,
}

impl NetworkHandle {
    /// Reads the record of the daemon at `paths` for its status. It listens
    /// by it once [`Self::start`]ed, on the sockets `handed` where they are on its
    /// addresses, until `shutdown`. What is served there reaches the daemon
    /// through `pipes`. `own_store` reads the credential store the daemon
    /// uses, for a record that names none; what is served keeps reading that
    /// one should the daemon choose another. Blocking.
    pub(super) fn read(
        paths: &DaemonPaths,
        handed: Vec<TcpListener>,
        pipes: Pipes,
        own_store: impl Fn() -> CredentialStoreBackend + Send + Sync + 'static,
        shutdown: &Shutdown,
    ) -> Self {
        let state = NetworkState::default();
        match record::read(&paths.state_dir) {
            Ok(None) => {}
            Ok(Some(record)) => {
                let addresses = record.addresses.iter();
                let addresses =
                    addresses.map(|entry| AddressState::new(entry, /*served*/ None));
                state.list(addresses.map(Arc::new).collect(), /*mcp_store*/ None);
            }
            Err(unread) => state.unread(&unread),
        }
        let services = Services::new(
            paths.home.clone(),
            paths.state_dir.clone(),
            pipes,
            Arc::new(own_store),
        );
        Self(Arc::new(Shared {
            state_dir: paths.state_dir.clone(),
            shutdown: shutdown.clone(),
            state,
            recorded: RecordedAddresses::new(paths.state_dir.clone()),
            network: tokio::sync::Mutex::new(Network::new(services, handed)),
            writing: Arc::default(),
        }))
    }

    /// Begins to listen.
    pub(super) fn start(&self) {
        let network = self.clone();
        tokio::spawn(async move { network.apply_now().await });
    }

    /// Makes where the daemon listens what the record says now, and returns
    /// how that goes once each address new to it was tried, or after
    /// [`TRY_TIMEOUT`]. One that cannot be listened on is no failure: the
    /// status says why, and it is tried again. Fails with [`Stopping`] on a
    /// daemon asked to stop. An unchanged entry keeps its socket and its connections, a
    /// changed one its socket. A record that does not read changes nothing,
    /// which the status says too, on each address that listens.
    ///
    /// Changes take turns, and one begun finishes though nobody waits for it.
    /// A connection the change closes is answered first, if it asked for the
    /// change: answer within [`ANSWER_TIMEOUT`].
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "what turns listening on comes next")
    )]
    pub(in crate::app) async fn apply(&self) -> anyhow::Result<NetworkStatus> {
        let network = self.clone();
        let applied = tokio::spawn(async move { network.apply_now().await });
        Ok(applied.await??)
    }

    /// Has `edit` change the record ([`record::change`]) and applies it
    /// ([`Self::apply`]). Fails only where nothing was written: a daemon
    /// asked to stop since leaves the record to the next one, and returns the
    /// status as it is.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "what turns listening on comes next")
    )]
    pub(in crate::app) async fn change<T: Send + 'static>(
        &self,
        edit: impl FnOnce(&mut Option<ListenRecord>) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<(T, NetworkStatus)> {
        let network = self.clone();
        // On its own, so that what is written is applied though the caller
        // goes away, as a device whose connection breaks.
        tokio::spawn(async move {
            let shared = Arc::clone(&network.0);
            let changed = tokio::task::spawn_blocking(move || {
                record::change_while(&shared.state_dir, edit, || Ok(shared.permit_write()?))
            })
            .await??;
            let status = network.apply_now().await;
            Ok((changed, status.unwrap_or_else(|Stopping| network.status())))
        })
        .await?
    }

    /// How listening goes, for `rho/daemon/status`; `None` for a daemon that
    /// was not set to listen.
    pub(in crate::app) fn report(&self) -> Option<NetworkStatus> {
        self.0.state.report()
    }

    /// Whether the daemon was set to listen, though maybe nowhere.
    pub(in crate::app) fn is_set(&self) -> bool {
        self.0.state.is_set()
    }

    fn status(&self) -> NetworkStatus {
        self.report()
            .unwrap_or_else(|| NetworkStatus::new(Vec::new()))
    }

    /// The store the daemon's own MCP server reads its tokens, webhooks and
    /// remotes from; `None` while it runs none.
    pub(in crate::app) fn mcp_store(&self) -> Option<Arc<dyn CredentialStore>> {
        self.0.state.mcp_store()
    }

    async fn apply_now(&self) -> Result<NetworkStatus, Stopping> {
        let shared = &*self.0;
        let followed = {
            let mut network = shared.network.lock().await;
            tokio::select! {
                biased;
                // What it leaves half done, [`Self::close`] finds in `network`.
                () = shared.shutdown.requested() => return Err(Stopping),
                followed = network.follow_record(shared) => followed,
            }
        };
        // The next change need not wait for this.
        if let Some(followed) = followed {
            tokio::select! {
                () = shared.shutdown.requested() => {}
                () = followed.settle(shared) => {}
            }
        }
        Ok(self.status())
    }

    /// Ends serving, once the daemon closed its connections: waits at most
    /// [`CLOSE_TIMEOUT`] for the requests under way, such as a pairing whose
    /// code is spent, and as long to take back the record of its addresses.
    /// An MCP call still waiting for its session then is cut short. Then has
    /// the webhook watches given up, within as long again.
    /// A record not taken back names a process that is gone, or is written
    /// anew by a restarted daemon that listens; one that no longer does, with
    /// the same pid, is taken for a bridge until it ends. Returns the sockets
    /// of a daemon about to restart, which still hold the connections made
    /// meanwhile.
    pub(super) async fn close(&self) -> Vec<TcpListener> {
        // A change under way ended as the daemon was asked to stop.
        let mut network = self.0.network.lock().await;
        network.close(&self.0).await
    }
}

impl Shared {
    /// What [`NetworkHandle::change`] holds as it writes the record, unless
    /// the daemon was asked to stop.
    fn permit_write(&self) -> Result<MutexGuard<'_, ()>, Stopping> {
        let writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        if self.shutdown.is_requested() {
            return Err(Stopping);
        }
        Ok(writing)
    }

    /// Resolves once no change writes the record, nor will, as the daemon was
    /// asked to stop.
    async fn writes_ended(&self) {
        let writing = Arc::clone(&self.writing);
        let ended = tokio::task::spawn_blocking(move || {
            drop(writing.lock().unwrap_or_else(PoisonError::into_inner));
        });
        // It does not panic, and nothing cancels it.
        let _ = ended.await;
    }
}

#[cfg(test)]
#[path = "listen_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "apply_tests.rs"]
mod apply_tests;
