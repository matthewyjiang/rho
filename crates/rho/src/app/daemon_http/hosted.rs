//! The bridge as the daemon serves it itself, on addresses it listens on
//! (`crate::app::daemon_listen`): what `rho daemon serve --http` serves, by
//! the same code, with the daemon at the other end of a pipe in place of its
//! socket.

use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
};

use hyper::{body::Incoming, Request, Response};
use rho_protocol::{ClientEnvironment, DaemonIdentity};
use tokio::io::DuplexStream;

pub(crate) use super::server::RECHECK_INTERVAL;
use super::{
    server::{
        handle, Allowed, BoxFuture, DaemonConnector, RunsIn, ServerState, Shared, StoreTokenLoader,
    },
    tokens::DaemonTokenSet,
};
use crate::{
    app::{
        http_connection::Body,
        http_newcomers::Progress,
        http_upgrade::Drain,
        mcp_server::{shared_reads::SharedReads, token_store::Accounts},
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

/// The bridge the daemon serves, on however many addresses.
pub(crate) struct HostedBridge {
    shared: Arc<Shared<PipeConnector, StoreTokenLoader>>,
    tokens: Arc<SharedReads<DaemonTokenSet>>,
}

impl HostedBridge {
    /// A bridge to the daemon `pipes` reaches, whose state is in
    /// `state_dir`, with its tokens, codes and links in `accounts`, which
    /// ends as `drain` begins.
    pub(crate) fn new(
        pipes: Pipes,
        accounts: Accounts,
        state_dir: PathBuf,
        drain: Arc<Drain>,
    ) -> Self {
        let loader = StoreTokenLoader::new(ServerLog::Daemon, accounts.clone());
        Self {
            tokens: Arc::clone(&loader.tokens),
            shared: Shared::new(
                RunsIn::Daemon,
                PipeConnector(pipes),
                loader,
                accounts,
                state_dir,
                drain,
            ),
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

    /// The reads of the devices' tokens.
    pub(crate) fn tokens(&self) -> &Arc<SharedReads<DaemonTokenSet>> {
        &self.tokens
    }
}

/// The bridge on one address.
#[derive(Clone)]
pub(crate) struct HostedAddress(Arc<ServerState<PipeConnector, StoreTokenLoader>>);

impl HostedAddress {
    /// Answers `request`, sent by `peer`.
    pub(crate) async fn handle(
        &self,
        request: Request<Incoming>,
        peer: SocketAddr,
        progress: &Progress,
    ) -> Response<Body> {
        handle(Arc::clone(&self.0), request, peer, progress).await
    }
}
