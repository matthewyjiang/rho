//! The tools over rmcp's streamable HTTP service, for hosts that reach MCP
//! servers by URL through a tunnel: `rho mcp serve --http`, and the server
//! the daemon runs on the addresses it listens on (`app::daemon_listen`).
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
    future::Future,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, header, Request, Response, StatusCode};
use rho_protocol::ClientEnvironment;
use rho_providers::credentials::CredentialStoreBackend;
use rmcp::transport::{
    common::http_header::HEADER_SESSION_ID,
    streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService},
};

use super::{
    remotes::{Servers, CALL_TIMEOUT},
    server_id,
    settings::{Settings, Terms},
    shared_reads::SharedReads,
    status::{self, RecordedTransport, UseRecorder},
    token_store::Accounts,
    tokens::TokenSet,
    watch::{WatchMode, Watches, WhyOff},
    DaemonControl, SessionTools, Transport,
};
use crate::app::{
    daemon_listen::record::{ListenAddress, Serves},
    http_connection::{self, Body, HalfSent},
    http_guard::{bearer_token, is_private, own_hosts, LOOPBACK_HOSTS},
    http_newcomers::{Newcomers, Progress},
    http_refusal_log::RefusalLog,
    http_upgrade::{adopted_listener, Drain, Upgrade},
    old_servers::Note,
    running_records::Registration,
    server_log::ServerLog,
    session_control::Limits,
};

/// The log of `rho mcp serve --http`.
const LOG: ServerLog = ServerLog::Stderr("rho mcp serve");

/// The longest the MCP HTTP server waits for calls under way before
/// re-executing in place: one forwarded call (`CALL_TIMEOUT`) plus 20 s to
/// flush its answer.
const DRAIN_TIMEOUT: Duration = CALL_TIMEOUT.saturating_add(Duration::from_secs(20));

/// The longest the server waits for calls under way once it was told to
/// stop. A call can last as long as `CALL_TIMEOUT`, for a host that waits on
/// a session; the session goes on without it, and the host calls again.
//
// A tripwire, as long as the bridge's: whoever stops the server waits for
// it, and launchd kills an agent 20 s after it told it to stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a stop waits for the webhook watches to be given up, which is at
/// most one write of a small file.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

#[path = "http_sessions.rs"]
mod sessions;

#[path = "http_refusals.rs"]
mod refusals;

use refusals::{Asked, Refusals};
use sessions::{Owner, Sessions};

/// The path the MCP endpoint answers on.
pub(crate) const ENDPOINT: &str = "/mcp";

/// How `rho mcp serve --http` listens.
pub(crate) struct HttpOptions {
    pub(crate) address: SocketAddr,
    /// `Host` values to accept besides loopback names, such as a tunnel's
    /// public hostname.
    pub(crate) allowed_hosts: Vec<String>,
    /// Browser origins to accept; requests with any other `Origin` are
    /// refused, and requests without one pass.
    pub(crate) allowed_origins: Vec<String>,
    /// The credential store this process opened, for the server's record.
    pub(crate) credential_store: CredentialStoreBackend,
    /// Its name and limits.
    pub(crate) terms: Terms,
    /// What it was set to, for the note it leaves the daemon.
    pub(crate) settings: Settings,
    /// The state directory of the rho home's daemon, for that note.
    pub(crate) state_dir: PathBuf,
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

type Service = StreamableHttpService<SessionTools, Sessions>;

/// An HTTP MCP server, on however many addresses ([`Self::on`]): one name,
/// one set of limits, and one set of webhook watches for them all.
pub(crate) struct HttpMcp {
    control: DaemonControl,
    tokens: Arc<SharedReads<TokenSet>>,
    servers: Servers,
    limits: Limits,
    watches: WatchMode,
    uses: UseRecorder,
    sessions: Arc<Sessions>,
    refusals: Refusals,
    /// Requests refused because the credential store did not say whose they
    /// are, which anyone who reaches the server can send.
    unread: RefusalLog,
    /// Where its tokens are, as its record says.
    credential_store: CredentialStoreBackend,
    /// `<rho home>/mcp-serve`.
    dir: PathBuf,
}

impl HttpMcp {
    /// A server that logs to `log`, on `terms`, with its tokens, webhook
    /// targets and remotes in `accounts`, of the store `credential_store`, and
    /// its files in `dir`, `<rho home>/mcp-serve`, reaching the daemon through
    /// `control`. Fails where the watches in `dir` cannot be read. Blocking,
    /// within a runtime.
    pub(crate) fn new(
        log: ServerLog,
        control: DaemonControl,
        accounts: Accounts,
        credential_store: CredentialStoreBackend,
        terms: Terms,
        dir: PathBuf,
    ) -> anyhow::Result<Self> {
        let watches = Watches::open(control.clone(), accounts.clone(), &terms, dir.clone())?;
        Ok(Self::with_watches(
            log,
            control,
            accounts,
            credential_store,
            terms,
            dir,
            watches,
        ))
    }

    /// The server the daemon runs: it reaches only the daemon it runs in,
    /// and where the watches cannot be read it serves on without them, as
    /// the daemon must not stop for them.
    pub(crate) fn in_daemon(
        accounts: Accounts,
        credential_store: CredentialStoreBackend,
        terms: Terms,
        dir: PathBuf,
    ) -> Self {
        let control = DaemonControl::within_daemon();
        let watches = Watches::open(control.clone(), accounts.clone(), &terms, dir.clone())
            .unwrap_or_else(|error| {
                tracing::error!("keeping no webhook watches: {error:#}");
                WatchMode::Off(WhyOff::Unread)
            });
        Self::with_watches(
            ServerLog::Daemon,
            control,
            accounts,
            credential_store,
            terms,
            dir,
            watches,
        )
    }

    fn with_watches(
        log: ServerLog,
        control: DaemonControl,
        accounts: Accounts,
        credential_store: CredentialStoreBackend,
        terms: Terms,
        dir: PathBuf,
        watches: WatchMode,
    ) -> Self {
        Self {
            control,
            servers: Servers::new(terms.name, accounts.clone()),
            limits: terms.limits,
            watches,
            uses: UseRecorder::start(dir.clone(), accounts.clone()),
            sessions: Arc::default(),
            refusals: Refusals::new(log, dir.clone()),
            unread: RefusalLog::new(log, "MCP requests without the saved tokens"),
            tokens: Arc::new(SharedReads::new(log, accounts)),
            credential_store,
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
            servers: self.servers.clone(),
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

/// Serves the tools on `options.address` until `shutdown` resolves or the
/// executable is replaced and upgraded in place, the sessions they start
/// running with `environment`.
pub(crate) async fn serve_http(
    control: DaemonControl,
    options: HttpOptions,
    environment: ClientEnvironment,
    shutdown: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    let ip = options.address.ip();
    if !is_private(ip) {
        anyhow::bail!(
            "rho mcp serve --http binds a loopback address, such as 127.0.0.1:8765, or this machine's address on a private network, such as 192.168.1.20:8765 or a NetBird or Tailscale peer's 100.x.y.z:8765, not {}; reach it from elsewhere through a tunnel",
            options.address
        );
    }
    crate::daemon::raise_open_file_limit();
    let listener = match options.inherited_listener {
        Some(socket) => adopted_listener(socket, options.address)?,
        None => tokio::net::TcpListener::bind(options.address)
            .await
            .with_context(|| format!("could not listen on {}", options.address))?,
    };
    let local = listener.local_addr()?;
    let server = Arc::new(HttpMcp::new(
        LOG,
        control,
        Accounts::rho(),
        options.credential_store,
        options.terms,
        options.dir,
    )?);
    // For a daemon that could serve the address itself. It holds the
    // environment, so it goes with the process.
    let note = Note::of_this_process(
        std::env::current_exe().context("could not find the rho executable")?,
        ListenAddress {
            address: local,
            serves: Serves::Mcp,
            url: None,
            allowed_hosts: options.allowed_hosts.clone(),
            allowed_origins: options.allowed_origins.clone(),
            environment: Some(environment.clone()),
        },
        options.credential_store,
        options.settings,
    )
    .leave(&options.state_dir);
    let served = server.on(
        ip,
        options.allowed_hosts,
        options.allowed_origins,
        environment,
    );
    let _registration = served.register(local);
    eprintln!("rho mcp serve listening on {}", url_on(local));
    if !own_hosts(ip).is_empty() {
        eprintln!(
            "rho mcp serve: plain HTTP on a network address: anyone who can read traffic on that network can read requests, bearer tokens included"
        );
    }
    let drain = Drain::new();
    let newcomers = Newcomers::new(LOG);
    let handle = move |request, _peer, progress| {
        let served = served.clone();
        async move { served.handle(request, &progress).await }
    };
    tokio::pin!(shutdown);
    let ending = async {
        let replaced = async {
            match &options.upgrade {
                Some(upgrade) => upgrade.replaced().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = &mut shutdown => None,
            version = replaced => Some(version),
        }
    };
    let replaced = http_connection::accept_until(
        &listener,
        &newcomers,
        &drain,
        HalfSent::Awaited,
        LOG,
        handle,
        ending,
    )
    .await?;
    if let (Some(version), Some(upgrade)) = (replaced, options.upgrade) {
        tokio::select! {
            biased;
            // Told to stop meanwhile, it does not go on as the new rho.
            () = shutdown => {}
            () = drain.settle_to_upgrade(&upgrade, &version, DRAIN_TIMEOUT) => {
                return Err(upgrade.relaunch(listener, &version))
            }
        }
    }
    stop(&server, listener, &drain).await;
    drop(note);
    Ok(())
}

/// Has another server able to take this one's place at once: it finds the
/// webhook watches free, and then the address. Calls under way are answered
/// meanwhile, for at most [`STOP_TIMEOUT`].
async fn stop(server: &Arc<HttpMcp>, listener: tokio::net::TcpListener, drain: &Drain) {
    let closing = Arc::clone(server);
    let closed = tokio::task::spawn_blocking(move || closing.close());
    if tokio::time::timeout(CLOSE_TIMEOUT, closed).await.is_err() {
        eprintln!(
            "rho mcp serve: still writing the webhook watches after CLOSE_TIMEOUT ({CLOSE_TIMEOUT:?}); the next MCP server may start without them"
        );
    }
    drop(listener);
    let left = drain.settle(STOP_TIMEOUT).await;
    if left > 0 {
        eprintln!(
            "rho mcp serve: {left} calls still under way after STOP_TIMEOUT ({STOP_TIMEOUT:?}); ending them"
        );
    }
}

impl HttpMcpAddress {
    /// Records that the server listens on `address`, for `rho/mcp/get` and
    /// for whatever changes its tokens, until the registration drops. Blocking.
    pub(crate) fn register(&self, address: SocketAddr) -> Option<Registration> {
        let transport = RecordedTransport::Http {
            url: url_on(address),
            credential_store: Some(self.server.credential_store.as_str().to_owned()),
        };
        status::register(&self.server.dir, &server_id(), transport)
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
