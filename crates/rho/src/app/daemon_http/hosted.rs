//! The bridge as the daemon serves it itself, on addresses it listens on
//! (`crate::app::daemon_listen`): what `rho daemon serve --http` serves, by
//! the same code, with the daemon at the other end of a pipe in place of its
//! socket.

use std::{future::Future, io, net::IpAddr, path::PathBuf, sync::Arc, time::Duration};

use rho_protocol::{ClientEnvironment, DaemonIdentity};
use tokio::{io::DuplexStream, net::TcpListener, sync::watch, time::timeout};

use super::{
    server::{
        accept_until, Allowed, BoxFuture, DaemonConnector, RunsIn, ServerState, Shared,
        StoreTokenLoader, TokenLoader, RECHECK_INTERVAL,
    },
    tokens::DaemonTokenSet,
};
use crate::{
    app::{
        http_newcomers::Newcomers,
        mcp_server::{
            shared_reads::{SharedError, READ_PATIENCE},
            token_store::Accounts,
        },
        mesh::store::LinkSet,
        server_log::ServerLog,
    },
    daemon::{Opener, Pipes},
};

/// Reaches the daemon this process is.
struct PipeConnector(Pipes);

impl DaemonConnector for PipeConnector {
    type Stream = DuplexStream;

    fn connect(&self, opener: &Opener) -> BoxFuture<anyhow::Result<Self::Stream>> {
        let opened = self.0.open(opener);
        Box::pin(async move { Ok(opened?) })
    }

    fn connect_reverse(&self, peer: DaemonIdentity) -> BoxFuture<anyhow::Result<Self::Stream>> {
        let opened = self.0.open_reverse(peer);
        Box::pin(async move { Ok(opened?) })
    }
}

/// The bridge's tokens, noting whether they could last be read, which the
/// daemon's status says: without them no device signs in.
struct WatchedTokens {
    tokens: StoreTokenLoader,
    /// Why the last read failed, as [`refusing`] says it, or that one hangs;
    /// none once one did neither.
    problem: watch::Sender<Option<String>>,
}

/// The problem while a read of the tokens hangs, as one that waits for a
/// person at a keychain's dialog does.
const UNANSWERED: &str = "the credential store is not answering";

impl WatchedTokens {
    /// Notes the problem `now`. Logs when one begins and ends, not each
    /// time it reads otherwise: a keyring's error can say how long ago it
    /// stopped answering.
    fn note(&self, now: Option<String>) {
        self.problem.send_if_modified(|problem| {
            match (&*problem, &now) {
                (None, Some(why)) => {
                    tracing::warn!("refusing connections from other machines: {why}");
                }
                (Some(_), None) => {
                    tracing::info!("taking connections from other machines again");
                }
                (Some(_), Some(_)) | (None, None) => {}
            }
            let changed = *problem != now;
            *problem = now;
            changed
        });
    }
}

impl TokenLoader for Arc<WatchedTokens> {
    fn load(&self) -> BoxFuture<anyhow::Result<DaemonTokenSet>> {
        let this = Arc::clone(self);
        Box::pin(async move {
            let mut loading = this.tokens.load();
            let loaded = match timeout(READ_PATIENCE, &mut loading).await {
                Ok(loaded) => loaded,
                Err(_) => {
                    this.note(Some(UNANSWERED.to_owned()));
                    loading.await
                }
            };
            this.note(loaded.as_ref().err().map(refusing));
            loaded
        })
    }

    fn load_links(&self) -> BoxFuture<anyhow::Result<LinkSet>> {
        self.tokens.load_links()
    }

    fn changed(&self) -> BoxFuture<()> {
        self.tokens.changed()
    }

    fn seen(&self, presented: &str) -> BoxFuture<anyhow::Result<()>> {
        self.tokens.seen(presented)
    }
}

/// Why the bridge refuses every connection after `error`, a failed read of
/// its tokens, for the daemon's status, which any paired device reads: what
/// is wrong with the store, never what it holds. The log says where saved
/// tokens are damaged.
fn refusing(error: &anyhow::Error) -> String {
    error
        .downcast_ref::<SharedError>()
        .and_then(SharedError::unavailable)
        .unwrap_or("the saved tokens are damaged")
        .to_owned()
}

/// The bridge the daemon serves, on however many addresses.
pub(crate) struct HostedBridge {
    shared: Arc<Shared<PipeConnector, Arc<WatchedTokens>>>,
    tokens: Arc<WatchedTokens>,
}

impl HostedBridge {
    /// A bridge to the daemon `pipes` reaches, whose state is in
    /// `state_dir`, with its tokens, codes and links in `accounts`.
    pub(crate) fn new(pipes: Pipes, accounts: Accounts, state_dir: PathBuf) -> Self {
        let tokens = Arc::new(WatchedTokens {
            tokens: StoreTokenLoader::new(ServerLog::Daemon, accounts.clone()),
            problem: watch::Sender::new(None),
        });
        Self {
            shared: Shared::new(
                RunsIn::Daemon,
                PipeConnector(pipes),
                Arc::clone(&tokens),
                accounts,
                state_dir,
            ),
            tokens,
        }
    }

    /// The bridge on an address of `ip`, taking requests whose `Host` and
    /// `Origin` are its own or among `hosts` and `origins`, with
    /// `environment` the base of its clients'.
    pub(crate) fn on(
        &self,
        ip: IpAddr,
        hosts: &[String],
        origins: &[String],
        environment: ClientEnvironment,
    ) -> anyhow::Result<HostedAddress> {
        Ok(HostedAddress(ServerState::new(
            Allowed::on(ip, hosts, origins)?,
            environment,
            Arc::clone(&self.shared),
        )))
    }

    /// Why no connection is let in now, once a read of the tokens failed or
    /// hangs. The addresses keep listening, and take connections again once
    /// a read does not.
    pub(crate) fn problem(&self) -> watch::Receiver<Option<String>> {
        self.tokens.problem.subscribe()
    }

    /// Reads the tokens once, and while they cannot be read again every
    /// [`RECHECK_INTERVAL`], so [`Self::problem`] is known before a device
    /// asks and ends without one. One that hangs is waited for.
    ///
    /// On macOS a read can ask a person at a keychain's dialog, which one
    /// they denied would bring back each time, so there the next read is a
    /// device's sign-in.
    pub(crate) fn watch_tokens(&self) -> impl Future<Output = ()> + Send + 'static {
        let tokens = Arc::clone(&self.tokens);
        let mut problem = self.problem();
        async move {
            loop {
                let _ = tokens.load().await;
                if cfg!(target_os = "macos") {
                    return;
                }
                // The sender is `tokens`, so it outlives this.
                let _ = problem.wait_for(Option::is_some).await;
                tokio::time::sleep(RECHECK_INTERVAL).await;
            }
        }
    }

    /// Tells every connection to close after the request it serves, and
    /// waits at most `limit` for them, and for the WebSockets the daemon
    /// closed to end. Returns how many it leaves under way.
    pub(crate) async fn settle(&self, limit: Duration) -> usize {
        self.shared.drain.settle(limit).await
    }
}

/// The bridge on one address.
pub(crate) struct HostedAddress(Arc<ServerState<PipeConnector, Arc<WatchedTokens>>>);

impl HostedAddress {
    /// Serves each connection `listener` accepts until `until` resolves, or
    /// the listener fails.
    pub(crate) async fn serve(
        &self,
        listener: &TcpListener,
        newcomers: &Newcomers,
        until: impl Future<Output = ()>,
    ) -> io::Result<()> {
        accept_until(listener, newcomers, &self.0, until).await
    }
}
