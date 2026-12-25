//! The bridge as the daemon serves it itself, on addresses it listens on
//! (`crate::app::daemon_listen`): what `rho daemon serve --http` serves, by
//! the same code, with the daemon at the other end of a pipe in place of its
//! socket.

use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use hyper::{body::Incoming, Request, Response};
use rho_protocol::{ClientEnvironment, DaemonIdentity};
use rho_sdk::CancellationToken;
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

/// How what one address serves ends: with its server, whose drain begins, or
/// before it ([`Self::take_away`]).
#[derive(Clone)]
pub(crate) struct AddressEnd {
    /// Counts each connection and each open WebSocket as under way, and tells
    /// each connection to close after the request it serves.
    pub(crate) drain: Arc<Drain>,
    /// Cancelled as the address is taken away: a client's WebSocket then
    /// closes once the daemon answered what it read of it.
    pub(super) closing: CancellationToken,
    /// Cancelled to end at once what did not close in time.
    pub(crate) cut: CancellationToken,
}

impl AddressEnd {
    pub(crate) fn new() -> Self {
        Self {
            drain: Arc::new(Drain::new()),
            closing: CancellationToken::new(),
            cut: CancellationToken::new(),
        }
    }

    /// Closes what is open on the address, which the server no longer
    /// listens on, though it runs on: each request under way is answered
    /// first, until `limit` resolves. Returns how many it cut short.
    pub(crate) async fn take_away(&self, limit: impl Future<Output = ()>) -> usize {
        self.closing.cancel();
        let left = tokio::select! {
            biased;
            left = self.drain.settle(Duration::MAX) => left,
            () = limit => self.drain.settle(Duration::ZERO).await,
        };
        self.cut.cancel();
        left
    }
}

/// The bridge the daemon serves, on however many addresses.
pub(crate) struct HostedBridge {
    shared: Arc<Shared<PipeConnector, StoreTokenLoader>>,
    tokens: Arc<SharedReads<DaemonTokenSet>>,
    /// Counts each redeem's store work, which runs on when whoever asked
    /// hangs up.
    redeems: Drain,
}

impl HostedBridge {
    /// A bridge to the daemon `pipes` reaches, whose state is in
    /// `state_dir`, with its tokens, codes and links in `accounts`.
    pub(crate) fn new(pipes: Pipes, accounts: Accounts, state_dir: PathBuf) -> Self {
        let redeems = Drain::new();
        let loader = StoreTokenLoader::new(ServerLog::Daemon, accounts.clone());
        Self {
            tokens: Arc::clone(&loader.tokens),
            shared: Shared::new(
                RunsIn::Daemon,
                PipeConnector(pipes),
                loader,
                accounts,
                state_dir,
                redeems.calls(),
            ),
            redeems,
        }
    }

    /// The bridge on an address of `ip`, taking requests whose `Host` and
    /// `Origin` are its own or among `hosts` and `origins`, with
    /// `environment` the base of its clients', until `end`.
    pub(crate) fn on(
        &self,
        ip: IpAddr,
        hosts: &[String],
        origins: &[String],
        environment: ClientEnvironment,
        end: AddressEnd,
    ) -> anyhow::Result<HostedAddress> {
        Ok(HostedAddress(ServerState::new(
            Allowed::on(ip, hosts, origins)?,
            environment,
            Arc::clone(&self.shared),
            end,
        )))
    }

    /// Waits at most `limit` for the store work of the redeems under way.
    /// Returns how many it leaves.
    pub(crate) async fn settle(&self, limit: Duration) -> usize {
        self.redeems.settle(limit).await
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
