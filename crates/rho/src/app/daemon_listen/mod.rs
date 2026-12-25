//! The daemon listening on the network itself, on the addresses a private
//! record names ([`record`]), in place of a bridge of its own process.
//!
//! Each address has a task that binds it, or takes over the socket the
//! daemon this one restarted from listened on, and serves it until the
//! daemon stops serving. An address that cannot be listened on, as one of a
//! VPN that is not up yet, is tried again until it can, and a broken one is
//! listened on anew; neither touches the others or the daemon's own socket.
//! `rho/daemon/status` says how each does.

mod record;
pub(crate) mod status_text;

use std::{
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};

use anyhow::Context as _;
use rho_protocol::{ClientEnvironment, NetworkAddress, NetworkService, NetworkStatus};
use rho_providers::credentials::CredentialStoreBackend;
use tokio::{sync::watch, task::JoinSet};

use self::record::{ListenAddress, ListenRecord};
use super::{
    daemon_http::{
        bridge_store::{self, OpenedOnUse, Recording},
        hosted::{HostedAddress, HostedBridge},
    },
    http_guard::is_private,
    http_newcomers::Newcomers,
    mcp_server::token_store::Accounts,
    server_log::ServerLog,
};
use crate::daemon::{DaemonPaths, Ending, Pipes, Shutdown};

/// How long after an address could not be listened on it is tried again.
//
// Trying 8 addresses the machine does not have cost 20 ms of CPU a minute
// at this interval (one Linux machine), so it can be as short as a person
// bringing a VPN up would want.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// How long a stopping daemon waits for the requests under way on the
/// addresses it listened on, and to take back its record of them, beside its
/// sessions' own wait.
//
// A pairing, the slowest of them, took 10 ms at most with the file store and
// 38 ms with gnome-keyring (50 each, one Linux machine), and none of 240
// sent as the daemon restarted ran into this. It runs beside the sessions'
// own 10 s, so it makes no restart longer that has a turn to save.
// Taking the record back took 4 ms at most (200 times, the same machine).
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// What the record asked for, read as the daemon starts, before it serves.
pub(super) struct Network {
    state: Arc<NetworkState>,
    record: Option<ListenRecord>,
    /// The sockets the daemon this one restarted from listened on.
    handed: Vec<TcpListener>,
}

/// How listening goes, for `rho/daemon/status`.
pub(super) struct NetworkState {
    addresses: Vec<Arc<AddressState>>,
    /// What keeps every address from listening, known from the start.
    problem: Option<String>,
    /// Why the addresses that listen refuse every connection now
    /// ([`HostedBridge::problem`]).
    tokens: OnceLock<watch::Receiver<Option<String>>>,
}

struct AddressState {
    asked: SocketAddr,
    serves: Vec<NetworkService>,
    now: Mutex<Now>,
}

/// What an address does now.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Now {
    Starting,
    /// It takes connections at the address it was bound to.
    Listening(SocketAddr),
    /// It does not, for this reason.
    Down(String),
}

impl AddressState {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that it does not listen, for `why`, and logs that unless it
    /// was so already.
    fn down(&self, why: String) {
        let mut now = self.now();
        let down = Now::Down(why);
        if *now != down {
            if let Now::Down(why) = &down {
                tracing::warn!(address = %self.asked, "not listening for other machines: {why}");
            }
            *now = down;
        }
    }

    /// The address now, which refuses connections for `refusing`.
    fn report(&self, refusing: Option<&str>) -> NetworkAddress {
        let (address, listening, problem) = match self.now().clone() {
            Now::Starting => (self.asked, false, None),
            Now::Listening(bound) => {
                let refusing = refusing.map(|why| format!("refusing connections: {why}"));
                // One that listens for the bridge still says what it leaves
                // out.
                let unserved = self.serves.contains(&NetworkService::Mcp);
                let problem = refusing.or_else(|| unserved.then(|| NO_MCP.to_owned()));
                (bound, true, problem)
            }
            Now::Down(why) => (self.asked, false, Some(why)),
        };
        NetworkAddress::new(address.to_string(), self.serves.clone(), listening)
            .with_problem(problem)
    }
}

/// The problem of an address that was set to serve MCP.
const NO_MCP: &str = "this rho's daemon does not serve MCP itself; `rho mcp serve --http` does";

impl NetworkState {
    pub(super) fn report(&self) -> NetworkStatus {
        let refusing = self
            .tokens
            .get()
            .and_then(|problem| problem.borrow().clone());
        let addresses = self.addresses.iter();
        NetworkStatus::new(
            addresses
                .map(|state| state.report(refusing.as_deref()))
                .collect(),
        )
        .with_problem(self.problem.clone())
    }
}

impl Network {
    /// What the record in `state_dir` asks for; `None` without one, which
    /// closes the sockets `handed`. Blocking.
    pub(super) fn read(state_dir: &Path, handed: Vec<TcpListener>) -> Option<Self> {
        let (record, unread) = match record::read(state_dir) {
            Ok(None) => return None,
            Ok(Some(record)) => (Some(record), None),
            Err(unread) => {
                tracing::warn!("not listening for other machines: {unread}");
                (None, Some(unread.to_string()))
            }
        };
        let addresses = record.iter().flat_map(|record| &record.addresses);
        let state = NetworkState {
            addresses: addresses
                .map(|entry| {
                    Arc::new(AddressState {
                        asked: entry.address,
                        serves: entry.serves.services(),
                        now: Mutex::new(Now::Starting),
                    })
                })
                .collect(),
            problem: unread,
            tokens: OnceLock::new(),
        };
        Some(Self {
            state: Arc::new(state),
            record,
            handed,
        })
    }

    pub(super) fn state(&self) -> Arc<NetworkState> {
        Arc::clone(&self.state)
    }

    /// Listens on every address until `shutdown`, serving the daemon
    /// `pipes` reaches. `own_store` is the credential store the daemon
    /// uses, for a record that names none; what is served here keeps
    /// reading that one should the daemon choose another.
    pub(super) fn listen(
        self,
        paths: &DaemonPaths,
        pipes: Pipes,
        own_store: impl FnOnce() -> CredentialStoreBackend,
        shutdown: &Shutdown,
    ) -> Option<Listening> {
        let Self {
            state,
            record,
            mut handed,
        } = self;
        let record = record?;
        let backend = record.credential_store.unwrap_or_else(own_store);
        let store = Arc::new(OpenedOnUse::new(paths.home.clone(), backend));
        let bridge = HostedBridge::new(pipes, Accounts::of(store), paths.state_dir.clone());
        let _ = state.tokens.set(bridge.problem());
        let recorded = Arc::new(RecordedAddresses {
            state_dir: paths.state_dir.clone(),
            backend,
            addresses: Arc::new(Mutex::new(Some(Vec::new()))),
        });
        // One for all, so more addresses hold no more connections open.
        let newcomers = Newcomers::new(ServerLog::Daemon);
        let asked: Vec<_> = record.addresses.iter().map(|entry| entry.address).collect();
        let mut serving = JoinSet::new();
        for (entry, state) in record.addresses.into_iter().zip(&state.addresses) {
            if !entry.serves.bridge() {
                state.down(NO_MCP.to_owned());
                continue;
            }
            let address = entry.address;
            let served = match host(&bridge, entry) {
                Ok(served) => served,
                Err(error) => {
                    state.down(format!("{error:#}"));
                    continue;
                }
            };
            let handed = take_over(&mut handed, address, &asked);
            let address = Address {
                served,
                state: Arc::clone(state),
                newcomers: newcomers.clone(),
                recorded: Arc::clone(&recorded),
                shutdown: shutdown.clone(),
            };
            serving.spawn(address.serve(handed));
        }
        let watching = tokio::spawn(bridge.watch_tokens());
        Some(Listening {
            bridge,
            recorded,
            serving,
            watching,
        })
    }
}

/// The bridge as `entry` asks for it, unless it is on an address this
/// machine may not serve plain HTTP on.
fn host(bridge: &HostedBridge, entry: ListenAddress) -> anyhow::Result<HostedAddress> {
    let ip = entry.address.ip();
    anyhow::ensure!(is_private(ip), "not a loopback or private network address");
    let environment = entry
        .environment
        .unwrap_or_else(ClientEnvironment::of_this_process);
    // The status shows any client why, so not which, which the log says:
    // hosts and origins are the machine's own business.
    bridge
        .on(
            ip,
            &entry.allowed_hosts,
            &entry.allowed_origins,
            environment,
        )
        .map_err(|error| {
            tracing::warn!(address = %entry.address, "not listening for other machines: {error:#}");
            anyhow::anyhow!("one of its allowed hosts or origins is not valid")
        })
}

/// The socket of `handed` for `address`, one of those `asked` for: the one
/// on it, or for port 0, which is any, one that no other of them names.
fn take_over(
    handed: &mut Vec<TcpListener>,
    address: SocketAddr,
    asked: &[SocketAddr],
) -> Option<TcpListener> {
    let same = |a: SocketAddr, b: SocketAddr| (a.ip(), a.port()) == (b.ip(), b.port());
    let at = handed.iter().position(|socket| {
        socket.local_addr().is_ok_and(|local| {
            same(local, address)
                || address.port() == 0
                    && local.ip() == address.ip()
                    && !asked.iter().any(|other| same(local, *other))
        })
    })?;
    Some(handed.swap_remove(at))
}

/// One address's task.
struct Address {
    served: HostedAddress,
    state: Arc<AddressState>,
    newcomers: Newcomers,
    recorded: Arc<RecordedAddresses>,
    shutdown: Shutdown,
}

impl Address {
    /// Serves the address, on `handed` first if there is one, until the
    /// daemon stops serving. A daemon about to restart gets its socket back,
    /// where connections wait for the restarted one meanwhile.
    async fn serve(self, mut handed: Option<TcpListener>) -> Option<TcpListener> {
        loop {
            match self.serve_once(handed.take()).await {
                Ok(listener) if self.shutdown.ending() == Ending::Restart => {
                    return listener
                        .into_std()
                        .inspect_err(
                            |error| tracing::warn!(%error, "could not hand on a network socket"),
                        )
                        .ok();
                }
                Ok(_) => return None,
                Err(error) => self.state.down(format!("{error:#}; trying again")),
            }
            tokio::select! {
                () = self.shutdown.requested() => return None,
                () = tokio::time::sleep(RETRY_INTERVAL) => {}
            }
        }
    }

    /// Serves the address until the daemon stops serving, which returns its
    /// listener, or until that fails.
    async fn serve_once(
        &self,
        handed: Option<TcpListener>,
    ) -> anyhow::Result<tokio::net::TcpListener> {
        let listener = match handed {
            Some(socket) => tokio::net::TcpListener::from_std(socket),
            None => tokio::net::TcpListener::bind(self.state.asked).await,
        }
        .context("could not listen there")?;
        let bound = listener.local_addr()?;
        // Before the first connection, as a bridge does: whatever acts on
        // its devices reads the store it reads.
        tokio::select! {
            biased;
            // The record can hang, as while another process holds its lock.
            // The socket is there all the same, to be handed on.
            () = self.shutdown.requested() => return Ok(listener),
            added = self.recorded.add(bound) => added?,
        }
        tracing::info!(address = %bound, "listening for other machines");
        *self.state.now() = Now::Listening(bound);
        let served = self
            .served
            .serve(&listener, &self.newcomers, self.shutdown.requested())
            .await;
        if let Err(error) = served {
            tokio::select! {
                () = self.shutdown.requested() => {}
                () = self.recorded.remove(bound) => {}
            }
            return Err(error).context("it stopped taking connections");
        }
        Ok(listener)
    }
}

/// The addresses the daemon is recorded as the bridge on
/// ([`bridge_store`]). A change of the record can hang, and runs on when
/// whoever asked for it no longer waits.
struct RecordedAddresses {
    state_dir: PathBuf,
    backend: CredentialStoreBackend,
    /// Held while the record changes, so only ever locked where blocking is
    /// fine. `None` once the daemon took its addresses back: a change that
    /// comes later must not record them again.
    addresses: Arc<Mutex<Option<Vec<SocketAddr>>>>,
}

impl RecordedAddresses {
    async fn add(&self, address: SocketAddr) -> anyhow::Result<()> {
        self.record(address, /*listens*/ true).await
    }

    async fn remove(&self, address: SocketAddr) {
        if let Err(error) = self.record(address, /*listens*/ false).await {
            tracing::warn!(%address, "could not take back a listening address: {error:#}");
        }
    }

    async fn record(&self, address: SocketAddr, listens: bool) -> anyhow::Result<()> {
        let (state_dir, backend) = (self.state_dir.clone(), self.backend);
        let addresses = Arc::clone(&self.addresses);
        tokio::task::spawn_blocking(move || {
            let mut addresses = addresses.lock().unwrap_or_else(PoisonError::into_inner);
            let addresses = addresses.as_mut().context("the daemon is stopping")?;
            addresses.retain(|recorded| *recorded != address);
            let mut now = addresses.clone();
            now.extend(listens.then_some(address));
            let daemon = Recording {
                backend,
                pid: std::process::id(),
                predecessor: None,
            };
            bridge_store::record(&state_dir, daemon, &now)?;
            *addresses = now;
            Ok(())
        })
        .await?
    }

    /// Takes back every address, for good, as the daemon stops serving.
    async fn withdraw(&self) {
        let state_dir = self.state_dir.clone();
        let addresses = Arc::clone(&self.addresses);
        let withdrawn = tokio::task::spawn_blocking(move || {
            let mut addresses = addresses.lock().unwrap_or_else(PoisonError::into_inner);
            *addresses = None;
            bridge_store::withdraw(&state_dir, std::process::id())
        });
        if let Err(error) = withdrawn.await.map_err(Into::into).and_then(|done| done) {
            tracing::warn!("could not take back where the daemon listened: {error:#}");
        }
    }
}

/// A daemon listening on the network.
pub(super) struct Listening {
    bridge: HostedBridge,
    recorded: Arc<RecordedAddresses>,
    serving: JoinSet<Option<TcpListener>>,
    watching: tokio::task::JoinHandle<()>,
}

impl Listening {
    /// Ends serving, once the daemon closed its connections: waits at most
    /// [`CLOSE_TIMEOUT`] for the requests under way, such as a pairing whose
    /// code is spent, and as long to take back the record of its addresses.
    /// One not taken back names a process that is gone, or is written anew
    /// by a restarted daemon that listens; one that no longer does, with the
    /// same pid, is taken for a bridge until it ends. Returns the sockets of
    /// a daemon about to restart, which still hold the connections made
    /// meanwhile.
    pub(super) async fn close(self) -> Vec<TcpListener> {
        let Self {
            bridge,
            recorded,
            mut serving,
            watching,
        } = self;
        watching.abort();
        // Each ends as the daemon is asked to stop, whatever it waits for
        // then, and cut off would lose its socket.
        let mut sockets = Vec::new();
        while let Some(served) = serving.join_next().await {
            match served {
                Ok(socket) => sockets.extend(socket),
                // Not this task's to end with: sessions are saved beside it.
                Err(error) => tracing::error!(%error, "serving a network address broke off"),
            }
        }
        let (left, withdrawn) = tokio::join!(
            bridge.settle(CLOSE_TIMEOUT),
            tokio::time::timeout(CLOSE_TIMEOUT, recorded.withdraw()),
        );
        if withdrawn.is_err() {
            tracing::warn!(
                "no longer waiting to take back where the daemon listened after CLOSE_TIMEOUT ({CLOSE_TIMEOUT:?}); another process may hold the lock of the bridge's record"
            );
        }
        if left > 0 {
            tracing::warn!(
                left,
                "ending connections from other machines still under way after CLOSE_TIMEOUT ({CLOSE_TIMEOUT:?})"
            );
        }
        sockets
    }
}

#[cfg(test)]
#[path = "listen_tests.rs"]
mod tests;
