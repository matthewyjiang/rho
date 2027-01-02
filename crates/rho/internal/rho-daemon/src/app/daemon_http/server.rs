//! The bridge's HTTP/1.1 and WebSocket server: `GET /ws`;
//! `POST /pair`, where a new device redeems a pairing code
//! ([`super::redeem`]); `POST /link` and `POST /link/finish`, where
//! another machine links with this one ([`super::link_redeem`]); and
//! `GET /machine` and `GET /peer`, where a linked machine keeps its link
//! with this one ([`super::peer`]).

use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use bytes::Bytes;
use futures_util::FutureExt as _;
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, header, Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rho_protocol::{BridgeUrl, ClientEnvironment, DaemonIdentity};
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::{
    handshake::derive_accept_key,
    protocol::{frame::coding::CloseCode, CloseFrame},
};

use super::{
    bridge::{close_frame, host_environment, relay_websocket},
    bridge::{Flow, Relayed},
    peer::{serve_machine, MACHINE_ENDPOINT, PEER_ENDPOINT},
    redeem::{Redeemer, PAIR_ENDPOINT},
    tokens::DaemonTokenSet,
};
use crate::app::{
    http_connection::Body,
    http_drain::Drain,
    http_guard::{
        bearer_token, check_host, check_origin, own_hosts, AllowedHost, AllowedOrigin, Refusal,
        LOOPBACK_HOSTS,
    },
    http_newcomers::Progress,
    http_refusal_log::RefusalLog,
    mcp_server::{shared_reads::SharedReads, token_store::Accounts},
    mesh::{
        link::{LINK_ENDPOINT, LINK_FINISH_ENDPOINT},
        store::LinkSet,
    },
};
use rho_daemon_link::daemon::Opener;

/// The bridge's WebSocket endpoint.
pub(super) const ENDPOINT: &str = "/ws";

/// Where clients reach a bridge that listens on `listen`.
pub(super) fn ws_url(listen: SocketAddr) -> anyhow::Result<BridgeUrl> {
    Ok(format!("ws://{listen}{ENDPOINT}").parse()?)
}

pub(super) type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// How the HTTP server opens a fresh raw stream to the local daemon for each
/// authenticated WebSocket connection.
pub(super) trait DaemonConnector: Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static;

    /// A stream for `opener`, for the relay that stamps each hello on it
    /// with that opener and nothing else.
    fn connect(&self, opener: &Opener) -> BoxFuture<anyhow::Result<Self::Stream>>;

    /// A fresh stream to the local daemon that opened as a reverse channel
    /// to linked machine `peer` (`rho_daemon_link::daemon::reverse`), on which the
    /// daemon is the client. `peer` is the machine whose token signed in.
    fn connect_reverse(&self, peer: DaemonIdentity) -> BoxFuture<anyhow::Result<Self::Stream>>;
}

/// How the HTTP server loads the active bearer token set: on each upgrade,
/// once more when its WebSocket starts relaying, and again whenever the set
/// may have changed, so a revoked or rotated token's WebSockets close.
pub(super) trait TokenLoader: Send + Sync + 'static {
    fn load(&self) -> BoxFuture<anyhow::Result<DaemonTokenSet>>;

    /// The machines linked with this one, whose tokens open a WebSocket
    /// too ([`Opener::Machine`]).
    fn load_links(&self) -> BoxFuture<anyhow::Result<LinkSet>>;

    /// Resolves once the set may have changed since this was called.
    fn changed(&self) -> BoxFuture<()>;

    /// Records that the token whose secret is `presented` reached the
    /// bridge now, as its record's `last_seen`. The future is spawned, so
    /// it may outlive the WebSocket; unlike a redeem it is not counted in
    /// the drain, since a write cut short leaves the last one in place.
    fn seen(&self, presented: &str) -> BoxFuture<anyhow::Result<()>>;
}

/// How often an open WebSocket refreshes its token's `last_seen`: on its
/// first token check, then on the first re-check at least this long after
/// the last refresh. A re-check every [`RECHECK_INTERVAL`] that only reads
/// the store does not rewrite it, so an open WebSocket writes the store
/// about once a minute rather than every few seconds.
//
// `last_seen` is shown to the minute ("seen 3 minutes ago"); a write took
// under a millisecond from the file store (one Mac, 20 writes).
pub(super) const LAST_SEEN_INTERVAL: Duration = Duration::from_secs(60);

/// How often each open WebSocket reads the token set again, which bounds
/// how long a revoked or rotated token's WebSockets stay open.
//
// A person who revokes a token expects it cut off by the time they look
// again, and `rho daemon token revoke` says within how long. A read of the
// set took 16 µs from the file credential store and 0.52 ms from the OS
// one through gnome-keyring (200 reads each, one Linux machine), so a
// hundred open WebSockets spend about 10 ms a second on it at most.
pub const RECHECK_INTERVAL: Duration = Duration::from_secs(5);

/// Production loader: reads rho's credential store fresh each time, since
/// `rho daemon token` changes it from another process, which tells this
/// one nothing.
pub(super) struct StoreTokenLoader {
    accounts: Accounts,
    pub(super) tokens: Arc<SharedReads<DaemonTokenSet>>,
    links: Arc<SharedReads<LinkSet>>,
}

impl StoreTokenLoader {
    pub(super) fn new(accounts: Accounts) -> Self {
        Self {
            tokens: Arc::new(SharedReads::new(accounts.clone())),
            links: Arc::new(SharedReads::new(accounts.clone())),
            accounts,
        }
    }
}

impl TokenLoader for StoreTokenLoader {
    fn load(&self) -> BoxFuture<anyhow::Result<DaemonTokenSet>> {
        let tokens = Arc::clone(&self.tokens);
        Box::pin(async move { tokens.load_fresh().await })
    }

    fn load_links(&self) -> BoxFuture<anyhow::Result<LinkSet>> {
        let links = Arc::clone(&self.links);
        Box::pin(async move { links.load_fresh().await })
    }

    fn changed(&self) -> BoxFuture<()> {
        Box::pin(tokio::time::sleep(RECHECK_INTERVAL))
    }

    fn seen(&self, presented: &str) -> BoxFuture<anyhow::Result<()>> {
        let (accounts, presented) = (self.accounts.clone(), presented.to_owned());
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                accounts
                    .update(|tokens: &mut DaemonTokenSet| {
                        Ok(tokens.mark_seen(&presented, super::tokens::unix_now()))
                    })
                    .map(drop)
            })
            .await?
        })
    }
}

/// Resolves with the close for a WebSocket `opener` opened whose bearer
/// secret `presented` no longer authenticates: a device's once its token
/// was revoked or rotated ([`until_revoked`]), a linked machine's once it
/// was unlinked ([`until_unlinked`]). Each checks as soon as the relay
/// starts, so a token revoked while its WebSocket opened is cut off then,
/// and again whenever the set may have changed. A set that cannot be read
/// closes the WebSocket too: a new connection could not authenticate
/// without it, so an open one must not outlive it.
async fn until_cut_off(tokens: &impl TokenLoader, presented: &str, opener: &Opener) -> CloseFrame {
    match opener {
        Opener::Device(name, _) => until_revoked(tokens, presented, name).await,
        Opener::Machine(peer) => until_unlinked(tokens, presented, peer).await,
    }
}

/// [`until_cut_off`] for the WebSocket of the device whose token is named
/// `token_name`. While the token authenticates, it also refreshes the
/// token's `last_seen`, at most every [`LAST_SEEN_INTERVAL`], beside the
/// checks rather than in their way: a write waits for the store's lock,
/// which a `rho daemon token` command may hold, and a revocation must not
/// wait behind it. One write runs at a time. A failed refresh is logged and
/// tried again at the next re-check; it never closes the WebSocket.
async fn until_revoked(tokens: &impl TokenLoader, presented: &str, token_name: &str) -> CloseFrame {
    let mut refreshed: Option<tokio::time::Instant> = None;
    let mut writing: Option<tokio::task::JoinHandle<anyhow::Result<()>>> = None;
    loop {
        if let Some(written) = writing.as_mut().and_then(|write| write.now_or_never()) {
            writing = None;
            if let Err(error) = written.map_err(anyhow::Error::from).and_then(|done| done) {
                tracing::warn!(target: "rho_coding_agent::app::daemon_http::server",
                    token = %token_name,
                    "could not record when daemon token was last seen: {error:#}"
                );
                refreshed = None;
            }
        }
        match tokens.load().await {
            Ok(set) if set.authenticate(presented).is_some() => {
                let due = refreshed.is_none_or(|at| at.elapsed() >= LAST_SEEN_INTERVAL);
                if due && writing.is_none() {
                    refreshed = Some(tokio::time::Instant::now());
                    writing = Some(tokio::spawn(tokens.seen(presented)));
                }
            }
            Ok(_) => {
                return close_frame(CloseCode::Policy, "the bearer token was revoked".to_owned())
            }
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_http::server",
                    "closing the WebSocket of daemon token {token_name:?}: could not read the daemon HTTP tokens to check it: {error:#}"
                );
                return close_frame(
                    CloseCode::Error,
                    "the server could not read its bearer tokens".to_owned(),
                );
            }
        }
        tokens.changed().await;
    }
}

/// [`until_cut_off`] for the WebSocket of linked machine `peer`: resolves
/// once no finished link holds `presented`, as after an unlink. A linked
/// machine's token keeps no `last_seen`.
async fn until_unlinked(
    tokens: &impl TokenLoader,
    presented: &str,
    peer: &DaemonIdentity,
) -> CloseFrame {
    loop {
        match tokens.load_links().await {
            Ok(links) if links.authenticate(presented).is_some() => {}
            Ok(_) => return close_frame(CloseCode::Policy, "the link was removed".to_owned()),
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_http::server",
                    "closing the WebSocket of linked machine {:?} ({}): could not read the machine links to check it: {error:#}",
                    peer.name, peer.id
                );
                return close_frame(
                    CloseCode::Error,
                    "the server could not read its machine links".to_owned(),
                );
            }
        }
        tokens.changed().await;
    }
}

/// What the server shares between every address it listens on.
pub(super) struct Shared<C, T> {
    connector: C,
    tokens: T,
    /// Answers `POST /pair`, `POST /link` and `POST /link/finish`.
    redeemer: Redeemer,
    /// Sign-ins that failed because the credential store did, which anyone
    /// who reaches the server can ask for.
    unread: RefusalLog,
    /// Counts each connection, each open WebSocket and each redeem's store
    /// work as under way, and tells each connection and WebSocket to close
    /// once the server stops or upgrades.
    pub(super) drain: Arc<Drain>,
}

impl<C: DaemonConnector, T: TokenLoader> Shared<C, T> {
    /// A server whose tokens `tokens` reads and `accounts` redeems codes
    /// into, for the daemon whose state is in `state_dir`, which ends as
    /// `drain` begins.
    pub(super) fn new(
        connector: C,
        tokens: T,
        accounts: Accounts,
        state_dir: std::path::PathBuf,
        drain: Arc<Drain>,
    ) -> Arc<Self> {
        Arc::new(Self {
            connector,
            tokens,
            unread: RefusalLog::new("sign-ins without the saved tokens"),
            redeemer: Redeemer::new(accounts, drain.calls(), state_dir),
            drain,
        })
    }

    /// Resolves once a WebSocket on which `flow` says who asks is to close
    /// because the server goes away.
    fn draining(&self, flow: Flow) -> BoxFuture<()> {
        match flow {
            // The daemon keeps no reverse channel among the connections it
            // closes, so the server ends those.
            Flow::Answers => Box::pin(self.drain.began()),
            // The daemon closes these, once it told each client why.
            Flow::Asks => Box::pin(std::future::pending()),
        }
    }
}

/// Which requests an address takes.
pub(super) struct Allowed {
    pub(super) hosts: Vec<AllowedHost>,
    pub(super) origins: Vec<AllowedOrigin>,
}

impl Allowed {
    /// What a server that listens on `ip` takes: the `Host`s of loopback and
    /// of `ip`, and `hosts` and `origins` besides.
    pub(super) fn on(ip: IpAddr, hosts: &[String], origins: &[String]) -> anyhow::Result<Self> {
        let own = own_hosts(ip);
        Ok(Self {
            hosts: LOOPBACK_HOSTS
                .into_iter()
                .chain(own.iter().map(String::as_str))
                .chain(hosts.iter().map(String::as_str))
                .map(AllowedHost::parse)
                .collect::<anyhow::Result<_>>()?,
            origins: origins
                .iter()
                .map(|origin| AllowedOrigin::parse(origin))
                .collect::<anyhow::Result<_>>()?,
        })
    }
}

/// What every connection accepted on one address shares.
pub(super) struct ServerState<C, T> {
    allowed: Allowed,
    /// The server's environment, the base of a remote client's.
    host_env: Map<String, Value>,
    pub(super) shared: Arc<Shared<C, T>>,
}

impl<C: DaemonConnector, T: TokenLoader> ServerState<C, T> {
    pub(super) fn new(
        allowed: Allowed,
        environment: ClientEnvironment,
        shared: Arc<Shared<C, T>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            allowed,
            host_env: host_environment(environment),
            shared,
        })
    }
}

/// What the bridge serves at a path.
#[derive(Clone, Copy)]
enum Route {
    /// `GET /ws`, with a device's token.
    WebSocket,
    /// `POST /pair`, without one.
    Pair,
    /// `POST /link`, without one.
    Link,
    /// `POST /link/finish`, with the token `POST /link` handed out.
    LinkFinish,
    /// `GET /machine`, without one.
    Machine,
    /// `GET /peer`, with a linked machine's token.
    Peer,
}

impl Route {
    fn of(path: &str) -> Option<Self> {
        match path {
            ENDPOINT => Some(Self::WebSocket),
            PAIR_ENDPOINT => Some(Self::Pair),
            LINK_ENDPOINT => Some(Self::Link),
            LINK_FINISH_ENDPOINT => Some(Self::LinkFinish),
            MACHINE_ENDPOINT => Some(Self::Machine),
            PEER_ENDPOINT => Some(Self::Peer),
            _ => None,
        }
    }
    /// Whether the [`super::redeem::Redeemer`] serves it, logging its
    /// refusals.
    fn is_redeem(self) -> bool {
        match self {
            Self::WebSocket | Self::Machine | Self::Peer => false,
            Self::Pair | Self::Link | Self::LinkFinish => true,
        }
    }
}

/// Answers `request`, sent by `peer`.
pub(super) async fn handle<C: DaemonConnector, T: TokenLoader>(
    state: Arc<ServerState<C, T>>,
    request: Request<Incoming>,
    peer: SocketAddr,
    progress: &Progress,
) -> Response<Body> {
    let shared = &state.shared;
    let Some(route) = Route::of(request.uri().path()) else {
        return refusal(StatusCode::NOT_FOUND, "not found");
    };
    if let Err(Refusal { status, reason }) = check_host(&request, &state.allowed.hosts)
        .and_then(|()| check_origin(&request, &state.allowed.origins))
    {
        if route.is_redeem() {
            shared.redeemer.refused(peer, reason);
        }
        return refusal(status, reason);
    }
    // Served without a device's token: a new device or machine has none
    // yet, a link's finish brings a linked machine's own, and which daemon
    // this is is asked before any token is sent.
    // A WebSocket's far end asks, but on `/peer`, where it answers.
    let arriving = |request: Request<Incoming>| request.map(|body| progress.arriving(body));
    let flow = match route {
        Route::Pair => return shared.redeemer.serve(arriving(request), peer).await,
        Route::Link => return shared.redeemer.serve_link(arriving(request), peer).await,
        Route::LinkFinish => {
            return shared
                .redeemer
                .serve_link_finish(arriving(request), peer)
                .await
        }
        Route::Machine => {
            progress.arrived();
            return serve_machine(shared.redeemer.state_dir.clone(), request.method()).await;
        }
        Route::WebSocket => Flow::Asks,
        Route::Peer => Flow::Answers,
    };
    // No body is read before the token is known.
    progress.arrived();
    let Some(presented) = bearer_token(&request) else {
        return unauthorized("missing bearer token");
    };
    let tokens = match shared.tokens.load().await {
        Ok(tokens) => tokens,
        Err(error) => {
            shared.unread.log(format_args!(
                "could not read the daemon HTTP tokens: {error:#}"
            ));
            return refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the server's tokens",
            );
        }
    };
    let opener = match tokens.authenticate(&presented) {
        Some(token) => Opener::Device(token.name.clone(), token.generation()),
        None => match shared.tokens.load_links().await {
            Ok(links) => match links.authenticate(&presented) {
                Some(link) => {
                    Opener::Machine(DaemonIdentity::new(link.peer.id.clone(), link.name.clone()))
                }
                None => return unauthorized("invalid bearer token"),
            },
            Err(error) => {
                shared
                    .unread
                    .log(format_args!("could not read the machine links: {error:#}"));
                return refusal(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "could not read the server's tokens",
                );
            }
        },
    };
    progress.signed_in();
    // The linked machine a `/peer` hands this daemon a reverse channel to.
    let reverse_to = match (flow, &opener) {
        (Flow::Asks, _) => None,
        (Flow::Answers, Opener::Machine(machine)) => Some(machine.clone()),
        (Flow::Answers, Opener::Device(..)) => {
            return refusal(
                StatusCode::FORBIDDEN,
                "only a linked machine opens /peer; a device's token opens /ws",
            )
        }
    };
    if request.method() != Method::GET {
        let mut response = refusal(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        response
            .headers_mut()
            .insert(header::ALLOW, header::HeaderValue::from_static("GET"));
        return response;
    }
    let Some(ws_key) = validate_websocket_upgrade(&request) else {
        let mut response = refusal(
            StatusCode::UPGRADE_REQUIRED,
            &format!("WebSocket upgrade required on {}", request.uri().path()),
        );
        response.headers_mut().insert(
            header::UPGRADE,
            header::HeaderValue::from_static("websocket"),
        );
        response.headers_mut().insert(
            header::SEC_WEBSOCKET_VERSION,
            header::HeaderValue::from_static("13"),
        );
        return response;
    };
    let connected = match reverse_to {
        None => shared.connector.connect(&opener).await,
        Some(machine) => shared.connector.connect_reverse(machine).await,
    };
    let daemon_stream = match connected {
        Ok(stream) => stream,
        Err(error) => {
            tracing::warn!(target: "rho_coding_agent::app::daemon_http::server", "could not reach the rho daemon: {error:#}");
            return refusal(
                StatusCode::SERVICE_UNAVAILABLE,
                &format!("could not reach the rho daemon: {error:#}"),
            );
        }
    };

    let accept = derive_accept_key(ws_key.as_bytes());
    let upgrade = hyper::upgrade::on(request);
    // Counted before the response, which ends the connection's own count, so
    // a drain that begins meanwhile waits for this WebSocket too.
    let call = state.shared.drain.calls().enter();
    let draining = shared.draining(flow);
    tokio::spawn(async move {
        let _call = call;
        match upgrade.await {
            Ok(upgraded) => {
                tracing::debug!(target: "rho_coding_agent::app::daemon_http::server", %opener, "accepted daemon WebSocket client");
                let shared = &state.shared;
                let cut_off = async {
                    tokio::select! {
                        close = until_cut_off(&shared.tokens, &presented, &opener) => close,
                        () = shared.drain.over.cancelled() => {
                            close_frame(CloseCode::Away, "server going away".to_owned())
                        }
                    }
                };
                let relayed = Relayed {
                    host_env: &state.host_env,
                    opener: &opener,
                    flow,
                };
                relay_websocket(
                    TokioIo::new(upgraded),
                    daemon_stream,
                    &relayed,
                    draining,
                    cut_off,
                )
                .await;
                tracing::debug!(target: "rho_coding_agent::app::daemon_http::server", %opener, "daemon WebSocket client disconnected");
            }
            Err(error) => {
                tracing::debug!(target: "rho_coding_agent::app::daemon_http::server", %opener, %error, "WebSocket upgrade failed");
            }
        }
    });

    let mut response = Response::new(Full::new(Bytes::new()).boxed());
    *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let headers = response.headers_mut();
    headers.insert(
        header::UPGRADE,
        header::HeaderValue::from_static("websocket"),
    );
    headers.insert(
        header::CONNECTION,
        header::HeaderValue::from_static("Upgrade"),
    );
    headers.insert(
        header::SEC_WEBSOCKET_ACCEPT,
        header::HeaderValue::from_str(&accept).expect("a base64 accept key is a valid header"),
    );
    response
}

/// Validates RFC 6455 client upgrade headers and returns `Sec-WebSocket-Key`.
fn validate_websocket_upgrade<B>(request: &Request<B>) -> Option<String> {
    let has_upgrade_ws = request
        .headers()
        .get_all(header::UPGRADE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|token| token.trim().eq_ignore_ascii_case("websocket"));
    let has_connection_upgrade = request
        .headers()
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|token| token.trim().eq_ignore_ascii_case("upgrade"));
    let version_ok = request
        .headers()
        .get(header::SEC_WEBSOCKET_VERSION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|version| version.trim() == "13");
    let key = request
        .headers()
        .get(header::SEC_WEBSOCKET_KEY)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|key| !key.is_empty())?;
    (has_upgrade_ws && has_connection_upgrade && version_ok).then(|| key.to_owned())
}

fn unauthorized(message: &str) -> Response<Body> {
    let mut response = refusal(StatusCode::UNAUTHORIZED, message);
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        header::HeaderValue::from_static("Bearer"),
    );
    response
}

pub(super) fn refusal(status: StatusCode, message: &str) -> Response<Body> {
    let mut response = Response::new(Full::new(Bytes::from(message.to_owned())).boxed());
    *response.status_mut() = status;
    response
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
