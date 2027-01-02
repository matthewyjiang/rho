//! The tools over rmcp's streamable HTTP service, for hosts that reach MCP
//! servers by URL, on the addresses the daemon listens on
//! (`app::daemon_listen`).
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
//! The requests it refuses, it says in its log (`http_refusals.rs`).
//!
//! The watches carry over a restart: they are on disk, and the next daemon
//! resumes them, delivering any news that came meanwhile. A delivery under
//! way may be sent again, as after a crash. A host's MCP session does not
//! carry over: the next daemon knows none, so the host starts a new one, as
//! the protocol has it do for a session the server no longer knows.

use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, header, Request, Response, StatusCode};
use rho_protocol::ClientEnvironment;
use rmcp::transport::{
    common::http_header::HEADER_SESSION_ID,
    streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService},
};

use super::{
    server_id,
    settings::Terms,
    shared_reads::SharedReads,
    status::{self, RecordedTransport, Registration, UseRecorder},
    token_store::Accounts,
    tokens::TokenSet,
    watch::{WatchMode, Watches, WhyOff},
    DaemonControl, SessionTools, Transport,
};
use crate::app::{
    http_connection::Body,
    http_guard::{bearer_token, own_hosts, LOOPBACK_HOSTS},
    http_newcomers::Progress,
    http_refusal_log::RefusalLog,
};
use rho_sessions::app::session_policy::Limits;

#[path = "http_sessions.rs"]
mod sessions;

#[path = "http_refusals.rs"]
mod refusals;

use refusals::{Asked, Refusals};
use sessions::{Owner, Sessions};

/// The path the MCP endpoint answers on.
pub const ENDPOINT: &str = "/mcp";

type Service = StreamableHttpService<SessionTools, Sessions>;

/// An HTTP MCP server, on however many addresses ([`Self::on`]): one name,
/// one set of limits, and one set of webhook watches for them all.
pub(crate) struct HttpMcp {
    control: DaemonControl,
    tokens: Arc<SharedReads<TokenSet>>,
    limits: Limits,
    watches: WatchMode,
    uses: UseRecorder,
    sessions: Arc<Sessions>,
    refusals: Refusals,
    /// Requests refused because the credential store did not say whose they
    /// are, which anyone who reaches the server can send.
    unread: RefusalLog,
    /// `<rho home>/mcp-serve`.
    dir: PathBuf,
}

impl HttpMcp {
    /// A server on `terms`, with its tokens and webhook targets in `accounts`
    /// and its files in `dir`, `<rho home>/mcp-serve`. It reaches only the
    /// daemon it runs in, and where the watches cannot be read it serves on
    /// without them, as
    /// the daemon must not stop for them.
    pub(crate) fn new(accounts: Accounts, terms: Terms, dir: PathBuf) -> Self {
        let control = DaemonControl::within_daemon();
        let watches = Watches::open(control.clone(), accounts.clone(), &terms, dir.clone())
            .unwrap_or_else(|error| {
                tracing::error!(target: "rho_coding_agent::app::mcp_server::http_server", "keeping no webhook watches: {error:#}");
                WatchMode::Off(WhyOff::Unread)
            });
        Self {
            control,
            limits: terms.limits,
            watches,
            uses: UseRecorder::start(dir.clone(), accounts.clone()),
            sessions: Arc::default(),
            refusals: Refusals::new(dir.clone()),
            unread: RefusalLog::new("MCP requests without the saved tokens"),
            tokens: Arc::new(SharedReads::new(accounts)),
            dir,
        }
    }

    /// The server on an address of `ip`, taking requests whose `Host` and
    /// `Origin` are its own or among `hosts` and `origins`, the sessions
    /// they start running with `environment`. An origin without a port
    /// allows any port ([`AllowedOrigin::with_port`]).
    ///
    /// [`AllowedOrigin::with_port`]: crate::app::http_guard::AllowedOrigin::with_port
    pub(crate) fn on(
        self: &Arc<Self>,
        ip: IpAddr,
        hosts: Vec<String>,
        origins: Vec<String>,
        environment: ClientEnvironment,
    ) -> HttpMcpAddress {
        let config = StreamableHttpServerConfig::default()
            .with_allowed_hosts(
                LOOPBACK_HOSTS
                    .iter()
                    .map(|host| (*host).to_owned())
                    .chain(own_hosts(ip))
                    .chain(hosts),
            )
            .with_allowed_origins(origins)
            .enforce_origin_validation();
        let tools = SessionTools {
            control: self.control.clone(),
            transport: Transport::Http {
                watches: self.watches.clone(),
                uses: self.uses.clone(),
            },
            environment,
            limits: self.limits,
        };
        HttpMcpAddress {
            service: StreamableHttpService::new(
                move || Ok(tools.clone()),
                Arc::clone(&self.sessions),
                config,
            ),
            server: Arc::clone(self),
        }
    }

    /// Gives the webhook watches up to the next server ([`Watches::close`]).
    /// Blocking.
    pub(crate) fn close(&self) {
        if let WatchMode::On(watches) = &self.watches {
            watches.close();
        }
    }

    /// The reads of the tokens.
    pub(crate) fn tokens(&self) -> &Arc<SharedReads<TokenSet>> {
        &self.tokens
    }
}

/// The server's endpoint on `address`.
fn url_on(address: SocketAddr) -> String {
    format!("http://{address}{ENDPOINT}")
}

/// The server on one address.
#[derive(Clone)]
pub(crate) struct HttpMcpAddress {
    server: Arc<HttpMcp>,
    service: Service,
}

impl HttpMcpAddress {
    /// Records that the server listens on `address`, for `rho/mcp/get`,
    /// until the registration drops. Blocking.
    pub(crate) fn register(&self, address: SocketAddr) -> Option<Registration> {
        let url = url_on(address);
        status::register(
            &self.server.dir,
            &server_id(),
            RecordedTransport::Http { url },
        )
    }

    /// Answers `request` on the endpoint, and says in the log when it
    /// refuses it. Any other path is not found, unsaid: an MCP client asks
    /// for its OAuth discovery documents there each time it starts.
    pub(crate) async fn handle(
        &self,
        request: Request<Incoming>,
        progress: &Progress,
    ) -> Response<Body> {
        if request.uri().path() != ENDPOINT {
            return refusal(StatusCode::NOT_FOUND, "not found");
        }
        let asked = Asked::of(&request);
        let (response, token) = self.authenticated(request, progress).await;
        self.server.refusals.observe(asked, token, response).await
    }

    /// Authenticates `request` and hands it to rmcp with its token's grant;
    /// with the answer, the token, once the request is found to carry one.
    async fn authenticated(
        &self,
        mut request: Request<Incoming>,
        progress: &Progress,
    ) -> (Response<Body>, Option<Owner>) {
        let server = &self.server;
        // rmcp reads the body, once the token is known.
        progress.arrived();
        let Some(presented) = bearer_token(&request) else {
            return (unauthorized("missing bearer token"), None);
        };
        // Read past the OS store's per-process cache, so a rotation or revoke
        // another process saved applies to the next request.
        let tokens = match server.tokens.load_fresh().await {
            Ok(tokens) => tokens,
            Err(error) => {
                server.unread.log(format_args!(
                    "could not read the MCP server tokens: {error:#}"
                ));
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
        progress.signed_in();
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
        (self.service.handle(request).await, Some(owner))
    }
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
