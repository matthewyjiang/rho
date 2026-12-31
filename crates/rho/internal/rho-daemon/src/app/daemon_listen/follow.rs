//! Following the record as it changes, so a command that writes it needs no
//! daemon restart, which would interrupt turns. Any change closes every
//! address and opens those the record names now, whose clients connect again.
//! A record that cannot all be served, as one half written, changes nothing.

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use rho_providers::credentials::CredentialStoreBackend;
use tokio::sync::watch;

use super::{
    record::{self, Saved},
    state::{NetworkNow, NetworkState},
    Listening, Network,
};
use rho_daemon_link::daemon::{DaemonPaths, Ending, Pipes, Shutdown};

/// How often the record is read again.
//
// One read of about a kilobyte, as often as the daemon looks at its
// executable (`UPGRADE_CHECK_INTERVAL`).
const CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// What the record asks for, first read before the daemon serves.
pub(in crate::app) struct Follower {
    state_dir: PathBuf,
    /// The file as last read.
    saved: Saved,
    /// The file as it is followed.
    followed: Saved,
    network: Option<Network>,
    state: watch::Sender<Option<Arc<NetworkState>>>,
}

impl Follower {
    /// Reads the record in `state_dir`. Blocking.
    pub(in crate::app) fn read(state_dir: &Path) -> Self {
        let saved = record::read(state_dir);
        let network = Network::of(&saved);
        let state = network.as_ref().map(|network| Arc::clone(&network.state));
        if let Some(problem) = state.as_ref().and_then(|state| state.problem.as_ref()) {
            tracing::warn!(target: "rho_coding_agent::app::daemon_listen::follow", "not listening for other machines: {problem}");
        }
        Self {
            state_dir: state_dir.to_owned(),
            followed: saved.clone(),
            saved,
            network,
            state: watch::Sender::new(state),
        }
    }

    /// How listening goes, on the addresses the record names by then.
    pub(in crate::app) fn state(&self) -> NetworkNow {
        self.state.subscribe()
    }

    /// Listens as the record says ([`Network::listen`]) until `shutdown`, and
    /// returns what is to be closed then.
    pub(in crate::app) async fn listen(
        mut self,
        mut handed: Vec<TcpListener>,
        paths: DaemonPaths,
        pipes: Pipes,
        own_store: impl Fn() -> CredentialStoreBackend,
        shutdown: Shutdown,
    ) -> Option<Listening> {
        loop {
            let until = Shutdown::default();
            let listening = self.network.take().and_then(|network| {
                network.listen(handed, &paths, pipes.clone(), &own_store, until.clone())
            });
            tokio::select! {
                () = shutdown.requested() => {
                    until.request(shutdown.ending(), |_| {});
                    return listening;
                }
                () = self.changed() => {}
            }
            tracing::info!(target: "rho_coding_agent::app::daemon_listen::follow", "network.json changed; listening as it says now");
            handed = match listening {
                Some(listening) => {
                    until.request(Ending::Restart, |_| {});
                    let drain = Arc::clone(&listening.hosted.drain);
                    let sockets = listening.close().await;
                    // Nobody stays connected to an address that is gone.
                    drain.over.cancel();
                    sockets
                }
                None => Vec::new(),
            };
            let state = self
                .network
                .as_ref()
                .map(|network| Arc::clone(&network.state));
            self.state.send_replace(state);
        }
    }

    /// Resolves once the record changed and `network` is what it asks for,
    /// all of which can be served.
    async fn changed(&mut self) {
        loop {
            tokio::time::sleep(CHECK_INTERVAL).await;
            let (dir, before) = (self.state_dir.clone(), self.saved.clone());
            let read = tokio::task::spawn_blocking(move || {
                let saved = record::read(&dir);
                (saved != before).then(|| (Network::of(&saved), saved))
            });
            let Ok(Some((network, saved))) = read.await else {
                continue;
            };
            self.saved = saved;
            if self.saved == self.followed {
                tracing::info!(target: "rho_coding_agent::app::daemon_listen::follow", "network.json is again as the daemon listens");
                continue;
            }
            if let Some(why) = network.as_ref().and_then(Network::refused) {
                tracing::warn!(target: "rho_coding_agent::app::daemon_listen::follow", "network.json changed, but the daemon listens as before: {why}");
                continue;
            }
            self.followed = self.saved.clone();
            self.network = network;
            return;
        }
    }
}
