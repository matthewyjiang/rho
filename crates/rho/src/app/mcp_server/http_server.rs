//! `rho mcp serve --http`: the tools over rmcp's streamable HTTP service,
//! for hosts that reach MCP servers by URL through a tunnel.
//!
//! What this layer guards, in order:
//! - it binds a loopback address, which the network reaches only through a
//!   tunnel the user set up, or an address on a private network
//!   (`app::http_guard`), such as an overlay network's, where the owner
//!   decided the network keeps plain HTTP private;
//! - every request carries a bearer token from `rho mcp token`, read from the
//!   credential store per request so rotation/revoke affects new requests,
//!   and the token's grant rides on the request to the core, which enforces
//!   it;
//! - every session ID belongs to the token name that initialized it, so
//!   another valid token cannot use its requests, streams, or deletion;
//! - rmcp checks the `Host` header (loopback names, plus the tunnel's
//!   `--allow-host`) and refuses any `Origin` that is not an
//!   `--allow-origin`, so a web page cannot drive it from a browser.
//!
//! Each request it refuses, it says on stderr (`http_refusals.rs`).
//!
//! Once bound, it records itself for its daemon (`status/`), takes the rho
//! home's webhook watches (`watch/`) and resumes them. Once `rho update`
//! replaced its executable, it upgrades in place (`app::http_upgrade`).
//!
//! The watches carry over an upgrade: they are on disk, and the new binary
//! resumes them, delivering any news that came meanwhile. A delivery under
//! way as the server re-executes may be sent again, as after a crash. A
//! host's MCP session does not carry over: the new binary knows none, so the
//! host starts a new one, as the protocol has it do for a session the server
//! no longer knows.

use std::{
    convert::Infallible, future::Future, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration,
};

use anyhow::Context;
use bytes::Bytes;
use http_body_util::{combinators::BoxBody, BodyExt, Full};
use hyper::{body::Incoming, header, Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rmcp::transport::{
    common::http_header::{HEADER_MCP_PROTOCOL_VERSION, HEADER_SESSION_ID},
    streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService},
};

use super::{
    remotes::{Servers, CALL_TIMEOUT},
    server_id,
    status::{self, RecordedTransport, UseRecorder},
    token_store,
    tokens::TokenSet,
    watch::Watches,
    DaemonControl, SessionTools, Transport,
};
use crate::app::{
    http_guard::{bearer_token, is_private, own_hosts, LOOPBACK_HOSTS},
    http_upgrade::{adopted_listener, Call, Drain, InFlight, Upgrade},
    session_control::Limits,
};

/// The longest the MCP HTTP server waits for calls under way before
/// re-executing in place: one forwarded call (`CALL_TIMEOUT`) plus 20 s to
/// flush its answer.
const DRAIN_TIMEOUT: Duration = CALL_TIMEOUT.saturating_add(Duration::from_secs(20));

#[path = "http_sessions.rs"]
mod sessions;

#[path = "http_refusals.rs"]
mod refusals;

use refusals::{Refusals, Refused};
use sessions::{Owner, Sessions};

/// The path the MCP endpoint answers on.
const ENDPOINT: &str = "/mcp";

/// How `rho mcp serve --http` listens.
pub(crate) struct HttpOptions {
    pub(crate) address: SocketAddr,
    /// `Host` values to accept besides loopback names, such as a tunnel's
    /// public hostname.
    pub(crate) allowed_hosts: Vec<String>,
    /// Browser origins to accept; requests with any other `Origin` are
    /// refused, and requests without one pass.
    pub(crate) allowed_origins: Vec<String>,
    /// The name webhook news says it is from (`--name`).
    pub(crate) name: String,
    /// What every call is held to: `--max-sessions`, and `--max-depth`,
    /// else `behavior.max_session_depth`.
    pub(crate) limits: Limits,
    /// How many sessions each token may watch at once (`--max-watches`).
    pub(crate) max_watches: u32,
    /// Where the watches and the server's record for its daemon are kept:
    /// `<rho home>/mcp-serve`.
    pub(crate) dir: PathBuf,
    /// The listening socket a re-executing server handed this one
    /// (`app::http_upgrade`), on `address`, to serve on in place of binding it.
    pub(crate) inherited_listener: Option<std::net::TcpListener>,
    /// How the server upgrades in place once its executable is replaced;
    /// without one it keeps its binary.
    pub(crate) upgrade: Option<Upgrade>,
}

type Body = BoxBody<Bytes, Infallible>;
type Service = StreamableHttpService<SessionTools, Sessions>;

struct HttpServer {
    service: Service,
    sessions: Arc<Sessions>,
    refusals: Refusals,
}

/// Serves the tools on `options.address` until the process is stopped,
/// the sessions they start running with `environment`.
pub(crate) async fn serve_http(
    control: DaemonControl,
    options: HttpOptions,
    environment: rho_protocol::ClientEnvironment,
) -> anyhow::Result<()> {
    let ip = options.address.ip();
    if !is_private(ip) {
        anyhow::bail!(
            "rho mcp serve --http binds a loopback address, such as 127.0.0.1:8765, or this machine's address on a private network, such as 192.168.1.20:8765 or a NetBird or Tailscale peer's 100.x.y.z:8765, not {}; reach it from elsewhere through a tunnel",
            options.address
        );
    }
    let own_hosts = own_hosts(ip);
    let listener = match options.inherited_listener {
        Some(socket) => adopted_listener(socket, options.address)?,
        None => tokio::net::TcpListener::bind(options.address)
            .await
            .with_context(|| format!("could not listen on {}", options.address))?,
    };
    let local = listener.local_addr()?;
    let url = format!("http://{local}{ENDPOINT}");
    let _registration = status::register(
        &options.dir,
        &server_id(),
        RecordedTransport::Http { url: url.clone() },
    );
    let uses = UseRecorder::start(options.dir.clone());
    let refusals = Refusals::new(options.dir.clone());
    let servers = Servers::new(options.name.clone());
    let limits = options.limits;
    let watches = Watches::open(
        control.clone(),
        options.name,
        options.max_watches,
        options.dir,
    )?;
    let config = StreamableHttpServerConfig::default()
        .with_allowed_hosts(
            LOOPBACK_HOSTS
                .iter()
                .map(|host| (*host).to_owned())
                .chain(own_hosts.iter().cloned())
                .chain(options.allowed_hosts),
        )
        .with_allowed_origins(options.allowed_origins)
        .enforce_origin_validation();
    let sessions = Arc::new(Sessions::default());
    let service: Service = StreamableHttpService::new(
        move || {
            Ok(SessionTools {
                control: control.clone(),
                transport: Transport::Http {
                    watches: watches.clone(),
                    uses: uses.clone(),
                },
                servers: servers.clone(),
                environment: environment.clone(),
                limits,
            })
        },
        Arc::clone(&sessions),
        config,
    );
    let server = Arc::new(HttpServer {
        service,
        sessions,
        refusals,
    });
    eprintln!("rho mcp serve listening on {url}");
    if !own_hosts.is_empty() {
        eprintln!(
            "rho mcp serve: plain HTTP on a network address: anyone who can read traffic on that network can read requests, bearer tokens included"
        );
    }
    let drain = Drain::new();
    let Some(upgrade) = options.upgrade else {
        let never = std::future::pending::<String>();
        return Ok(accept_until(&listener, &server, &drain, never)
            .await
            .map(drop)?);
    };
    let version = accept_until(&listener, &server, &drain, upgrade.replaced()).await?;
    Err(drain
        .finish(upgrade, &version, listener, DRAIN_TIMEOUT)
        .await)
}

/// Serves each connection `listener` accepts until `replaced` resolves
/// with the version to upgrade to; connections that `drain` tells to
/// close close after the call they serve.
async fn accept_until(
    listener: &tokio::net::TcpListener,
    server: &Arc<HttpServer>,
    drain: &Drain,
    replaced: impl Future<Output = String>,
) -> std::io::Result<String> {
    tokio::pin!(replaced);
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => accepted?.0,
            version = &mut replaced => return Ok(version),
        };
        let server = Arc::clone(server);
        let calls = drain.calls();
        let began = drain.began();
        tokio::spawn(async move {
            let last_post = LastPost::default();
            let handler = hyper::service::service_fn(move |request: Request<Incoming>| {
                let server = Arc::clone(&server);
                last_post.serving(&calls, request.method());
                async move { Ok::<_, Infallible>(handle(&server, request).await) }
            });
            let connection = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), handler);
            tokio::pin!(connection);
            let ended = tokio::select! {
                ended = connection.as_mut() => ended,
                () = began => {
                    connection.as_mut().graceful_shutdown();
                    connection.await
                }
            };
            if let Err(error) = ended {
                tracing::debug!(%error, "MCP HTTP connection ended");
            }
        });
    }
}

/// A connection's latest POST, which carries a tool call, counted as under
/// way until the connection serves its next request or closes, so an
/// upgrade waits for it. Not until its body drops: hyper drops a body
/// before it writes and flushes the body's last chunk, and a re-execution
/// in that gap cuts the response short. HTTP/1 serves one request at a
/// time, so the next request starts only once this response was written.
/// A GET opens a host's event stream, which lasts as long as the host
/// keeps it, so an upgrade does not wait for those.
#[derive(Default)]
struct LastPost(Arc<std::sync::Mutex<Option<Call>>>);

impl LastPost {
    /// Starts serving a request with `method`: a POST is counted in
    /// `in_flight`, and the connection's previous POST no longer is.
    fn serving(&self, in_flight: &InFlight, method: &hyper::Method) {
        let call = (method == hyper::Method::POST).then(|| in_flight.enter());
        let mut last = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *last = call;
    }
}

/// Serves `request` on the endpoint, and says on stderr when it refuses
/// it. Any other path is not found, unsaid: an MCP client asks for its
/// OAuth discovery documents there each time it starts.
async fn handle(server: &HttpServer, request: Request<Incoming>) -> Response<Body> {
    if request.uri().path() != ENDPOINT {
        return refusal(StatusCode::NOT_FOUND, "not found");
    }
    let method = request.method().clone();
    // mcp-remote starts with a GET before it initializes, so without a
    // protocol version, to learn whether the server wants OAuth, which rmcp
    // answers 400. A host that lost its session sends the version it
    // negotiated.
    let probe =
        method == Method::GET && !request.headers().contains_key(HEADER_MCP_PROTOCOL_VERSION);
    let (response, token) = authenticated(server, request).await;
    if probe && response.status() == StatusCode::BAD_REQUEST {
        return response;
    }
    let (response, reason) = refusals::refusal_reason(response).await;
    if let Some(reason) = reason {
        let status = response.status();
        server
            .refusals
            .note(Refused {
                method,
                status,
                reason,
                token,
            })
            .await;
    }
    response
}

/// Authenticates `request` and hands it to rmcp with its token's grant;
/// with the answer, the token, once the request is found to carry one.
async fn authenticated(
    server: &HttpServer,
    mut request: Request<Incoming>,
) -> (Response<Body>, Option<Owner>) {
    let Some(presented) = bearer_token(&request) else {
        return (unauthorized("missing bearer token"), None);
    };
    // Read past the OS store's per-process cache, so a rotation or revoke
    // another process saved applies to the next request.
    let tokens = match token_store::load_fresh::<TokenSet>().await {
        Ok(tokens) => tokens,
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "could not read the MCP server tokens");
            let response = refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the server's tokens",
            );
            return (response, None);
        }
    };
    let Some(token) = tokens.authenticate(&presented) else {
        return (unauthorized("invalid bearer token"), None);
    };
    let owner = Owner(token.name.clone());
    if request
        .headers()
        .get(HEADER_SESSION_ID)
        .is_some_and(|id| !server.sessions.owns(id, &owner))
    {
        // Do not disclose whether a session exists for a different
        // principal: rmcp's text for a session it does not know.
        let response = refusal(StatusCode::NOT_FOUND, "Not Found: Session not found");
        return (response, Some(owner));
    }
    request.extensions_mut().insert(owner.clone());
    request.extensions_mut().insert(token.grant());
    (server.service.handle(request).await, Some(owner))
}

fn unauthorized(message: &str) -> Response<Body> {
    let mut response = refusal(StatusCode::UNAUTHORIZED, message);
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        header::HeaderValue::from_static("Bearer"),
    );
    response
}

fn refusal(status: StatusCode, message: &str) -> Response<Body> {
    let mut response = Response::new(Full::new(Bytes::from(message.to_owned())).boxed());
    *response.status_mut() = status;
    response
}
