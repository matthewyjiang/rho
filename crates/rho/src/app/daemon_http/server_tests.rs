use std::{
    collections::BTreeMap,
    io::{Read as _, Write as _},
    net::SocketAddr,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use pretty_assertions::assert_eq;
use rho_protocol::{
    frame_channel, methods, BuildId, Client, ClientEnvironment, ClientHello, ClientInfo,
    CredentialStoreKind, CredentialStoreStatus, DaemonInfo, DaemonNotification, DaemonStatus,
    DetachReason, HandshakeOptions, JobListResponse, JobState, ModelChoice, ModelOptions, ModelRef,
    PermissionMode, PermissionModeOptions, ProtocolVersion, Replay, RestartCost, RpcError, Seq,
    Service, SessionAttachParams, SessionAttachResponse, SessionEvent, SessionId, SessionNewParams,
    SessionNewResponse, SessionOptions, SettingsService, StatusParams, StoreSelectedBy, StreamId,
    Subscription, PROTOCOL_VERSION,
};
use rho_providers::credentials::CredentialError;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream},
    net::TcpListener,
    sync::{oneshot, Notify},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        client::IntoClientRequest,
        http::{header, HeaderValue, StatusCode},
        protocol::{frame::coding::CloseCode, CloseFrame},
        Error as WsError, Message as WsMessage,
    },
};

use rho_protocol::{DaemonId, DaemonIdentity, PairResponse};
use rho_providers::credentials::MemoryCredentialStore;
use tempfile::TempDir;

use super::{
    accept_until, AddressEnd, Allowed, BoxFuture, DaemonConnector, RunsIn, ServerState, Shared,
    TokenLoader,
};
use crate::app::mesh::{
    identity,
    link::{link_features, LinkRequest, LINK_ENDPOINT},
    store::{DialToken, LinkSet, Linked},
};
use crate::app::server_log::ServerLog;
use crate::app::{
    daemon_http::{
        pairing_codes::{DeviceName, MintedCode, PairingCodeSet},
        redeem::PAIR_ENDPOINT,
        test_store::CodesStore,
        tokens::{unix_now, DaemonTokenSet},
    },
    http_guard::{AllowedHost, AllowedOrigin},
    http_newcomers::Newcomers,
    mcp_server::token_store::Accounts,
};
use crate::daemon::Opener;

/// Accounts in a credential store of the test's own, with their lock files
/// in a directory the returned `TempDir` holds.
fn test_accounts() -> (Accounts, TempDir) {
    let locks = TempDir::new().unwrap();
    let accounts = Accounts::at(
        Arc::new(MemoryCredentialStore::default()),
        locks.path().to_owned(),
    );
    (accounts, locks)
}

fn test_options() -> SessionOptions {
    let model = ModelRef {
        provider: "test".to_owned(),
        model: "model-1".to_owned(),
    };
    SessionOptions {
        model: ModelOptions {
            current: model.clone(),
            auth: "test-api-key".to_owned(),
            available: vec![ModelChoice {
                model,
                label: "model-1".to_owned(),
                reasoning: None,
            }],
        },
        reasoning: None,
        fast_mode: None,
        permission_mode: PermissionModeOptions {
            current: PermissionMode::Supervised,
            available: vec![PermissionMode::Supervised],
        },
        commands: Vec::new(),
        added_dirs: Vec::new(),
    }
}

struct FakeDaemon {
    last_env: Mutex<Option<BTreeMap<String, String>>>,
    events_tx: Mutex<Option<rho_protocol::Publisher>>,
    /// When set, `rho/session/new` reports it started on `entered`, then
    /// answers only once `release` fires.
    held_session_new: Mutex<Option<HeldCall>>,
}

struct HeldCall {
    entered: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

impl FakeDaemon {
    fn new() -> Self {
        Self {
            last_env: Mutex::new(None),
            events_tx: Mutex::new(None),
            held_session_new: Mutex::new(None),
        }
    }
}

impl SettingsService for FakeDaemon {}

impl Service for FakeDaemon {
    fn refused_newer(&self, _client: ProtocolVersion) -> RestartCost {
        RestartCost {
            in_progress: 0,
            clients: 0,
        }
    }

    fn skewed(&self, _client: &ClientInfo, _build: &BuildId) -> RestartCost {
        RestartCost {
            in_progress: 0,
            clients: 0,
        }
    }

    async fn status(&self) -> DaemonStatus {
        DaemonStatus {
            pid: 4242,
            version: "3.3.0-test".to_owned(),
            protocol: PROTOCOL_VERSION,
            started_at: 1_700_000_000,
            uptime_secs: 12,
            jobs: 0,
            in_progress: 0,
            socket: PathBuf::from("/tmp/fake.sock"),
            credential_store: CredentialStoreStatus {
                store: CredentialStoreKind::File,
                selected_by: StoreSelectedBy::Config,
                unreachable: None,
            },
            upgrade: None,
        }
    }

    async fn stop(&self) {}
    async fn restart(&self) {}

    async fn list_jobs(&self) -> JobListResponse {
        JobListResponse { jobs: Vec::new() }
    }

    async fn new_session(&self, params: SessionNewParams) -> Result<SessionNewResponse, RpcError> {
        let held = self.held_session_new.lock().unwrap().take();
        if let Some(HeldCall { entered, release }) = held {
            let _ = entered.send(());
            let _ = release.await;
        }
        let env: BTreeMap<String, String> = params.environment.into_iter().collect();
        *self.last_env.lock().unwrap() = Some(env);
        Ok(SessionNewResponse {
            session: SessionId::new("sess-1"),
            options: test_options(),
            worktree: None,
        })
    }

    async fn attach_session(
        &self,
        _params: SessionAttachParams,
    ) -> Result<(SessionAttachResponse, Subscription), RpcError> {
        let (publisher, subscription) = rho_protocol::subscription(16, Vec::new());
        let _ = publisher.try_publish(
            Seq(1),
            SessionEvent::Notice {
                text: "hello over ws".to_owned(),
            },
        );
        *self.events_tx.lock().unwrap() = Some(publisher);
        Ok((
            SessionAttachResponse {
                stream: StreamId::new("stream-1"),
                workspace: PathBuf::from("/tmp"),
                replay: Replay::Tail,
                replay_events: 0,
                state: JobState::Idle,
                turn: None,
                turn_elapsed_ms: None,
                inputs: Vec::new(),
                background: Vec::new(),
                title: None,
                options: test_options(),
            },
            subscription,
        ))
    }
}

struct InMemoryConnector {
    service: Arc<FakeDaemon>,
}

impl DaemonConnector for InMemoryConnector {
    type Stream = DuplexStream;

    fn connect(&self, _: &Opener) -> BoxFuture<anyhow::Result<Self::Stream>> {
        let service = Arc::clone(&self.service);
        Box::pin(async move {
            let (client_side, server_side) = tokio::io::duplex(64 * 1024);
            let info = DaemonInfo {
                version: "3.3.0-test".to_owned(),
                pid: 4242,
                build: BuildId::of_this_crate(),
            };
            tokio::spawn(async move {
                let _ = rho_protocol::serve_connection(
                    server_side,
                    &info,
                    service,
                    std::future::pending::<()>(),
                )
                .await;
            });
            Ok(client_side)
        })
    }

    fn connect_reverse(&self, _: DaemonIdentity) -> BoxFuture<anyhow::Result<Self::Stream>> {
        Box::pin(async { anyhow::bail!("the test daemon takes no reverse channels") })
    }
}

/// Reads the tokens in `accounts`, the store `POST /pair` redeems into,
/// and says they changed whenever a test notifies `changes`, as the
/// production loader says every few seconds. It counts the times it
/// records a token seen in `seen_writes`.
struct SharedTokenLoader {
    accounts: Accounts,
    changes: Arc<Notify>,
    seen_writes: Arc<std::sync::atomic::AtomicUsize>,
}

impl SharedTokenLoader {
    fn new(accounts: Accounts) -> Self {
        Self {
            accounts,
            changes: Arc::default(),
            seen_writes: Arc::default(),
        }
    }
}

impl TokenLoader for SharedTokenLoader {
    fn load(&self) -> BoxFuture<anyhow::Result<DaemonTokenSet>> {
        let loaded = self.accounts.load();
        Box::pin(async move { loaded })
    }

    fn load_links(&self) -> BoxFuture<anyhow::Result<LinkSet>> {
        let loaded = self.accounts.load();
        Box::pin(async move { loaded })
    }

    fn changed(&self) -> BoxFuture<()> {
        let changes = Arc::clone(&self.changes);
        Box::pin(async move { changes.notified().await })
    }

    fn seen(&self, presented: &str) -> BoxFuture<anyhow::Result<()>> {
        let marked = self
            .accounts
            .update(|tokens: &mut DaemonTokenSet| Ok(tokens.mark_seen(presented, unix_now())))
            .map(drop);
        self.seen_writes.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { marked })
    }
}

struct TestHarness {
    addr: SocketAddr,
    secret: String,
    daemon: Arc<FakeDaemon>,
    /// The store the server reads tokens from and `POST /pair` redeems in.
    accounts: Accounts,
    _locks: TempDir,
    /// Tells the server's open WebSockets the token set changed.
    token_changes: Arc<Notify>,
    state: Arc<ServerState<InMemoryConnector, SharedTokenLoader>>,
    shutdown: oneshot::Sender<()>,
    server: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl TestHarness {
    async fn start() -> Self {
        let (accounts, locks) = test_accounts();
        Self::start_in(accounts, locks).await
    }

    /// A harness whose tokens and codes are kept in `accounts`.
    async fn start_in(accounts: Accounts, locks: TempDir) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let secret = accounts
            .update(|tokens: &mut DaemonTokenSet| tokens.rotate("test-client"))
            .unwrap()
            .secret()
            .to_owned();
        let daemon = Arc::new(FakeDaemon::new());
        let (shutdown, stopped) = oneshot::channel::<()>();
        let host_env = ClientEnvironment::from_iter([
            ("PATH".to_owned(), "/host/bin".to_owned()),
            ("HOST_ONLY".to_owned(), "yes".to_owned()),
            // As when a session's command started the bridge.
            ("RHO_SESSION_ID".to_owned(), "starter".to_owned()),
        ]);
        let loader = SharedTokenLoader::new(accounts.clone());
        let token_changes = Arc::clone(&loader.changes);
        let end = AddressEnd::new();
        let state = ServerState::new(
            Allowed {
                hosts: ["localhost", "127.0.0.1", "::1", "tunnel.example.com"]
                    .into_iter()
                    .map(|host| AllowedHost::parse(host).unwrap())
                    .collect(),
                origins: vec![AllowedOrigin::parse("https://ui.example.com").unwrap()],
            },
            host_env,
            Shared::new(
                RunsIn::OwnProcess(ServerLog::Stderr("test")),
                InMemoryConnector {
                    service: Arc::clone(&daemon),
                },
                loader,
                accounts.clone(),
                locks.path().to_owned(),
                end.drain.calls(),
            ),
            end,
        );
        let server = tokio::spawn({
            let state = Arc::clone(&state);
            async move {
                accept_until(
                    &listener,
                    &Newcomers::with_limit(ServerLog::Stderr("test"), MAX_NEWCOMERS),
                    &state,
                    async {
                        let _ = stopped.await;
                    },
                )
                .await
            }
        });
        Self {
            addr,
            secret,
            daemon,
            accounts,
            _locks: locks,
            token_changes,
            state,
            shutdown,
            server,
        }
    }

    async fn stop(self) {
        let _ = self.shutdown.send(());
        self.server.await.unwrap().unwrap();
    }

    /// Changes the token set the server reads, as `rho daemon token` does.
    fn tokens<T>(&self, change: impl FnOnce(&mut DaemonTokenSet) -> T) -> T {
        self.accounts
            .update(|tokens: &mut DaemonTokenSet| Ok(change(tokens)))
            .unwrap()
    }
}

/// How many connections without a token the harness takes: few, so a test
/// can fill it.
const MAX_NEWCOMERS: usize = 16;

/// A WebSocket request to `addr` carrying bearer `secret`.
fn authorized_request(
    addr: SocketAddr,
    secret: &str,
) -> tokio_tungstenite::tungstenite::handshake::client::Request {
    let mut request = format!("ws://{addr}/ws").into_client_request().unwrap();
    request.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {secret}")).unwrap(),
    );
    request
}

/// How the server's side of a WebSocket ended, and how many binary frames
/// it sent: the daemon's compressed stream, once its hello answer named a
/// codec.
struct Pumped {
    close: Option<CloseFrame>,
    binary_frames: usize,
}

/// Connects a `rho_protocol::Client` over WebSocket `request`, asking the
/// daemon for what `options` name. The returned task ends once the server's
/// side does.
async fn connect_client(
    request: tokio_tungstenite::tungstenite::handshake::client::Request,
    options: HandshakeOptions,
) -> (
    Client,
    rho_protocol::Notifications,
    tokio::task::JoinHandle<Pumped>,
) {
    let (ws, _) = connect_async(request).await.unwrap();
    let (mut ws_sink, mut ws_stream) = ws.split();
    let (frame_stream, incoming, mut outgoing) = frame_channel();
    let pump_in = tokio::spawn(async move {
        let mut binary_frames = 0;
        while let Some(Ok(message)) = ws_stream.next().await {
            let delivered = match message {
                WsMessage::Text(text) => incoming.send(text.to_string()),
                WsMessage::Binary(payload) => {
                    binary_frames += 1;
                    incoming.send_binary(payload.to_vec())
                }
                WsMessage::Close(close) => {
                    return Pumped {
                        close,
                        binary_frames,
                    }
                }
                _ => Ok(()),
            };
            if delivered.is_err() {
                break;
            }
        }
        Pumped {
            close: None,
            binary_frames,
        }
    });
    tokio::spawn(async move {
        while let Some(frame) = outgoing.recv().await {
            if ws_sink.send(WsMessage::Text(frame.into())).await.is_err() {
                break;
            }
        }
        let _ = ws_sink.close().await;
    });
    let hello = ClientHello::frontend(ClientInfo {
        name: "ws-test".to_owned(),
        version: "0.1.0".to_owned(),
    });
    let (client, notifications, hello) =
        Client::handshake_with_options(frame_stream, hello, options)
            .await
            .unwrap();
    assert_eq!(hello.daemon.pid, 4242);
    (client, notifications, pump_in)
}

fn session_new_params(environment: ClientEnvironment) -> SessionNewParams {
    SessionNewParams {
        cwd: PathBuf::from("/tmp"),
        environment,
        agent: None,
        setup: Default::default(),
        parent: None,
        grant: None,
        worktree: false,
    }
}

/// The status `request` gets from the harness, and its `WWW-Authenticate`.
async fn status_of(request: reqwest::RequestBuilder) -> (StatusCode, Option<String>) {
    let response = request.send().await.unwrap();
    let challenge = response
        .headers()
        .get(header::WWW_AUTHENTICATE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    (response.status(), challenge)
}

// Covers: a request naming a `Host` the server does not answer to (DNS
// rebinding) or carrying an unlisted browser `Origin` (cross-site
// WebSocket hijacking) is refused, though its bearer token is good.
// Owner: daemon_http::server.
#[tokio::test]
async fn an_unlisted_host_or_origin_is_refused() {
    let harness = TestHarness::start().await;
    let ws = || {
        crate::reqwest_client()
            .get(format!("http://{}/ws", harness.addr))
            .bearer_auth(&harness.secret)
    };
    assert_eq!(
        [
            status_of(ws().header(header::HOST, "evil.example.com")).await,
            status_of(ws().header(header::ORIGIN, "https://evil.example.com")).await,
        ],
        [(StatusCode::FORBIDDEN, None), (StatusCode::FORBIDDEN, None)]
    );
    harness.stop().await;
}

// Covers: `/ws` needs a bearer token the server holds, asking for one with
// `WWW-Authenticate: Bearer` when it is missing or unknown, and a revoked
// token refuses the next upgrade without a restart.
// Owner: daemon_http::server.
#[tokio::test]
async fn a_websocket_needs_a_bearer_token_the_server_holds() {
    let harness = TestHarness::start().await;
    let ws = || crate::reqwest_client().get(format!("http://{}/ws", harness.addr));
    let refused = (StatusCode::UNAUTHORIZED, Some("Bearer".to_owned()));
    assert_eq!(
        [
            status_of(ws()).await,
            status_of(ws().bearer_auth("wrong")).await,
        ],
        [refused.clone(), refused]
    );

    harness.tokens(|tokens| tokens.revoke("test-client"));
    match connect_async(authorized_request(harness.addr, &harness.secret)).await {
        Err(WsError::Http(response)) => assert_eq!(response.status(), StatusCode::UNAUTHORIZED),
        other => panic!("expected a 401 refusal, got {other:?}"),
    }
    harness.stop().await;
}

// Covers: only a WebSocket upgrade on `/ws` is served: another path is not
// found, before any token is asked for, and an authorized request with
// another method is not allowed, or as a plain GET is asked to upgrade.
// Owner: daemon_http::server.
#[tokio::test]
async fn only_a_websocket_upgrade_on_ws_is_served() {
    let harness = TestHarness::start().await;
    let client = crate::reqwest_client();
    let base = format!("http://{}", harness.addr);
    assert_eq!(
        [
            status_of(client.get(format!("{base}/other"))).await,
            status_of(
                client
                    .post(format!("{base}/ws"))
                    .bearer_auth(&harness.secret)
            )
            .await,
            status_of(
                client
                    .get(format!("{base}/ws"))
                    .bearer_auth(&harness.secret)
            )
            .await,
        ],
        [
            (StatusCode::NOT_FOUND, None),
            (StatusCode::METHOD_NOT_ALLOWED, None),
            (StatusCode::UPGRADE_REQUIRED, None),
        ]
    );
    harness.stop().await;
}

// Covers: a real rho_protocol::Client completes rho/hello, calls RPCs (with
// host environment overlay, less the session that started the bridge), and receives live rho/session/event notifications
// over WebSocket via rho_protocol::frame_channel(), plain or, when it offers
// zstd, reading the daemon's compressed stream from binary frames.
// Owner: daemon_http server + bridge + rho-protocol frame_stream.
#[tokio::test]
async fn rho_protocol_client_runs_rpc_and_notifications_over_websocket() {
    for options in [HandshakeOptions::default(), HandshakeOptions::compressed()] {
        runs_rpc_and_notifications_over_websocket(options).await;
    }
}

async fn runs_rpc_and_notifications_over_websocket(options: HandshakeOptions) {
    // The client and the daemon read one process environment, so a shell
    // that turned compression off turns off both the offer and the answer.
    let compressed = !options.compression.is_empty();
    let harness = TestHarness::start().await;
    let mut request = authorized_request(harness.addr, &harness.secret);
    request.headers_mut().insert(
        header::ORIGIN,
        HeaderValue::from_static("https://ui.example.com"),
    );
    let (client, mut notifications, pump_in) = connect_client(request, options).await;

    let status = client
        .request::<methods::Status>(&StatusParams {})
        .await
        .unwrap();
    assert_eq!(status.pid, 4242);

    // Empty/partial client environment inherits host_env with client overrides.
    let created = client
        .request::<methods::SessionNew>(&session_new_params(ClientEnvironment::from_iter([(
            "CLIENT_VAR".to_owned(),
            "42".to_owned(),
        )])))
        .await
        .unwrap();
    assert_eq!(created.session, SessionId::new("sess-1"));
    assert_eq!(
        harness.daemon.last_env.lock().unwrap().clone(),
        Some(BTreeMap::from([
            ("CLIENT_VAR".to_owned(), "42".to_owned()),
            ("HOST_ONLY".to_owned(), "yes".to_owned()),
            ("PATH".to_owned(), "/host/bin".to_owned()),
        ]))
    );

    // Attach and receive streamed notification + detach reason on close.
    let attached = client
        .request::<methods::SessionAttach>(&SessionAttachParams {
            session: SessionId::new("sess-1"),
            after: None,
            environment: ClientEnvironment::default(),
            setup: Default::default(),
        })
        .await
        .unwrap();
    assert_eq!(attached.stream, StreamId::new("stream-1"));

    let note = notifications.recv().await.unwrap();
    match note {
        DaemonNotification::SessionEvent(params) => {
            assert_eq!(
                params.event,
                SessionEvent::Notice {
                    text: "hello over ws".to_owned()
                }
            );
        }
        other => panic!("expected SessionEvent, got {other:?}"),
    }

    if let Some(publisher) = harness.daemon.events_tx.lock().unwrap().take() {
        publisher.close(DetachReason::DaemonStopping);
    }
    let detached = notifications.recv().await.unwrap();
    match detached {
        DaemonNotification::SessionDetached(params) => {
            assert_eq!(params.reason, DetachReason::DaemonStopping);
        }
        other => panic!("expected SessionDetached, got {other:?}"),
    }

    drop(client);
    let pumped = pump_in.await.unwrap();
    assert_eq!(pumped.binary_frames > 0, compressed);
    harness.stop().await;
}

// Covers: revoking a token, or rotating it, closes its open WebSockets
// with `Policy` once the server reads the set again, and leaves another
// token's WebSocket serving.
// Owner: daemon_http::server token re-check + bridge close.
#[tokio::test]
async fn a_revoked_or_rotated_token_closes_its_open_websockets() {
    let harness = TestHarness::start().await;
    let (rotated_secret, kept_secret) = harness.tokens(|tokens| {
        (
            tokens.rotate("rotated").unwrap().secret().to_owned(),
            tokens.rotate("kept").unwrap().secret().to_owned(),
        )
    });
    let plain = HandshakeOptions::default;
    let (revoked, _notifications, revoked_closed) =
        connect_client(authorized_request(harness.addr, &harness.secret), plain()).await;
    let (rotated, _rotated_notifications, rotated_closed) =
        connect_client(authorized_request(harness.addr, &rotated_secret), plain()).await;
    let (kept, _kept_notifications, _) =
        connect_client(authorized_request(harness.addr, &kept_secret), plain()).await;
    // A round trip each: every relay now waits on the token set's changes.
    for client in [&revoked, &rotated, &kept] {
        client
            .request::<methods::Status>(&StatusParams {})
            .await
            .unwrap();
    }

    harness.tokens(|tokens| {
        assert!(tokens.revoke("test-client"));
        tokens.rotate("rotated").unwrap();
    });
    harness.token_changes.notify_waiters();

    for closed in [revoked_closed, rotated_closed] {
        assert_eq!(
            closed.await.unwrap().close.map(|frame| frame.code),
            Some(CloseCode::Policy)
        );
    }
    kept.request::<methods::Status>(&StatusParams {})
        .await
        .unwrap();
    harness.stop().await;
}

// Covers: a linked machine's token opens the WebSocket as that machine,
// which the daemon hears from the bridge alone (its hello was a
// frontend's), so it may call session control and nothing else, and its
// WebSocket closes with `Policy` once the machine is unlinked.
// Owner: daemon_http::server linked machines + bridge stamp.
#[tokio::test]
async fn a_linked_machines_token_controls_sessions_until_it_is_unlinked() {
    let harness = TestHarness::start().await;
    let its_token: rho_protocol::BridgeToken =
        format!("rho_daemon_{}", "1".repeat(64)).parse().unwrap();
    let mac = rho_protocol::DaemonId::new("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d").unwrap();
    let linked = Linked {
        peer: rho_protocol::DaemonIdentity::new(mac.clone(), "mac"),
        url: "ws://100.75.181.167:8766/ws".to_owned(),
        dial_token: DialToken::from(&its_token),
        its_token: its_token.clone(),
        may_there: None,
    };
    harness
        .accounts
        .update(|links: &mut LinkSet| Ok(links.linked(linked, unix_now())))
        .unwrap()
        .unwrap();
    let (client, _notifications, closed) = connect_client(
        authorized_request(harness.addr, its_token.secret()),
        HandshakeOptions::default(),
    )
    .await;
    let status = client.request::<methods::Status>(&StatusParams {}).await;
    let jobs = client
        .request::<methods::JobList>(&rho_protocol::JobListParams {})
        .await;
    assert_eq!(
        (
            status.err().and_then(|error| error.error_code()),
            jobs.map(|jobs| jobs.jobs.len()).ok(),
        ),
        (Some(rho_protocol::ErrorCode::NotForLinkedMachines), Some(0))
    );

    harness
        .accounts
        .update(|links: &mut LinkSet| Ok(links.unlink(mac.as_str())))
        .unwrap();
    harness.token_changes.notify_waiters();
    assert_eq!(
        closed.await.unwrap().close.map(|frame| frame.code),
        Some(CloseCode::Policy)
    );
    harness.stop().await;
}

/// Admits the upgrade's read with `admitting` and answers every later read
/// with `after`. The set never says it changed, so only a check made
/// without waiting for a change can read `after`.
struct CheckedOnceLoader {
    admitting: DaemonTokenSet,
    after: Result<DaemonTokenSet, CredentialError>,
    admitted: AtomicBool,
}

impl TokenLoader for CheckedOnceLoader {
    fn load(&self) -> BoxFuture<anyhow::Result<DaemonTokenSet>> {
        let answer = if !self.admitted.swap(true, Ordering::SeqCst) {
            Ok(self.admitting.clone())
        } else {
            self.after.clone().map_err(anyhow::Error::new)
        };
        Box::pin(async move { answer })
    }

    fn load_links(&self) -> BoxFuture<anyhow::Result<LinkSet>> {
        Box::pin(async { Ok(LinkSet::default()) })
    }

    fn changed(&self) -> BoxFuture<()> {
        Box::pin(std::future::pending())
    }

    fn seen(&self, _: &str) -> BoxFuture<anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

// Covers: the server checks an open WebSocket's token as soon as it opens,
// not only once the set changes, and fails closed: a token revoked while
// its WebSocket opened closes it with `Policy`, and a set the check cannot
// read closes it with `Error`.
// Owner: daemon_http::server token re-check.
#[tokio::test]
async fn the_first_token_check_closes_a_revoked_or_unreadable_tokens_websocket() {
    let mut admitting = DaemonTokenSet::default();
    let secret = admitting.rotate("checked").unwrap().secret().to_owned();
    let cases = [
        (
            "revoked while it opened",
            Ok(DaemonTokenSet::default()),
            CloseCode::Policy,
        ),
        (
            "keyring locked",
            Err(CredentialError::StoreUnavailable(
                "the keyring is locked".to_owned(),
            )),
            CloseCode::Error,
        ),
    ];
    let (accounts, _locks) = test_accounts();
    for (case, after, expected) in cases {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let end = AddressEnd::new();
        let state = ServerState::new(
            Allowed {
                hosts: vec![AllowedHost::parse("127.0.0.1").unwrap()],
                origins: Vec::new(),
            },
            ClientEnvironment::default(),
            Shared::new(
                RunsIn::OwnProcess(ServerLog::Stderr("test")),
                InMemoryConnector {
                    service: Arc::new(FakeDaemon::new()),
                },
                CheckedOnceLoader {
                    admitting: admitting.clone(),
                    after,
                    admitted: AtomicBool::new(false),
                },
                accounts.clone(),
                std::path::PathBuf::new(),
                end.drain.calls(),
            ),
            end,
        );
        let (stop, stopped) = oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            accept_until(
                &listener,
                &Newcomers::with_limit(ServerLog::Stderr("test"), MAX_NEWCOMERS),
                &state,
                async {
                    let _ = stopped.await;
                },
            )
            .await
        });

        let (mut ws, _) = connect_async(authorized_request(addr, &secret))
            .await
            .unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                match ws.next().await {
                    Some(Ok(WsMessage::Close(frame))) => break frame,
                    Some(Ok(_)) => continue,
                    other => panic!("{case}: expected a Close frame, got {other:?}"),
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{case}: the WebSocket stayed open"));
        assert_eq!(closed.map(|frame| frame.code), Some(expected), "{case}");

        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }
}

// Covers: non-Rust clients sending binary WebSocket frames are closed cleanly
// with CloseCode::Unsupported (1003).
// Owner: daemon_http::bridge.
#[tokio::test]
async fn binary_websocket_frames_are_refused_with_unsupported() {
    let harness = TestHarness::start().await;
    let mut request = format!("ws://{}/ws", harness.addr)
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", harness.secret)).unwrap(),
    );

    let (mut ws, _) = connect_async(request).await.unwrap();
    ws.send(WsMessage::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();

    let closed = loop {
        match ws.next().await {
            Some(Ok(WsMessage::Close(frame))) => break frame,
            Some(Ok(_)) => continue,
            other => panic!("expected Close frame, got {other:?}"),
        }
    };
    assert_eq!(closed.map(|frame| frame.code), Some(CloseCode::Unsupported));

    harness.stop().await;
}

// Covers: while someone without a token holds as many connections as the
// bridge takes, from the device's own address, as through a proxy, a device
// with a token still gets in, and the WebSocket it had open stays.
// Owner: daemon_http::server, which tells the newcomers' limit who signed in.
#[tokio::test]
async fn a_device_gets_in_past_a_flood_without_a_token() {
    let harness = TestHarness::start().await;
    let request = || authorized_request(harness.addr, &harness.secret);
    let (mut before, _) = connect_async(request()).await.unwrap();
    let mut flood = Vec::new();
    for _ in 0..=MAX_NEWCOMERS {
        let mut held = tokio::net::TcpStream::connect(harness.addr).await.unwrap();
        held.write_all(b"GET /ws HTTP/1.1\r\n").await.unwrap();
        flood.push(held);
    }
    // Ends once the bridge closed the oldest, so it was full.
    let _ = flood[0].read_to_end(&mut Vec::new()).await;

    let (mut after, _) = connect_async(request()).await.unwrap();
    for ws in [&mut before, &mut after] {
        ws.send(WsMessage::Ping(vec![1].into())).await.unwrap();
        let answer = ws.next().await.unwrap().unwrap();
        assert_eq!(answer, WsMessage::Pong(vec![1].into()));
    }
    harness.stop().await;
}

// Covers: an in-place upgrade stops accepting and hands back the listening
// socket, and each open WebSocket gets the daemon's answer to a request
// already under way before it closes with `Away`; the drain ends once it has.
// Owner: daemon_http::server in-place upgrade + bridge close ordering.
#[tokio::test]
async fn upgrade_delivers_answers_under_way_then_closes_with_away() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (accounts, _locks) = test_accounts();
    let secret = accounts
        .update(|tokens: &mut DaemonTokenSet| tokens.rotate("upgrade-test"))
        .unwrap()
        .secret()
        .to_owned();
    let daemon = Arc::new(FakeDaemon::new());
    let (entered_tx, entered) = oneshot::channel();
    let (release, release_rx) = oneshot::channel();
    *daemon.held_session_new.lock().unwrap() = Some(HeldCall {
        entered: entered_tx,
        release: release_rx,
    });
    let end = AddressEnd::new();
    let state = ServerState::new(
        Allowed {
            hosts: vec![AllowedHost::parse("127.0.0.1").unwrap()],
            origins: Vec::new(),
        },
        ClientEnvironment::default(),
        Shared::new(
            RunsIn::OwnProcess(ServerLog::Stderr("test")),
            InMemoryConnector { service: daemon },
            SharedTokenLoader::new(accounts.clone()),
            accounts,
            std::path::PathBuf::new(),
            end.drain.calls(),
        ),
        end,
    );
    let (upgrade_tx, replaced) = oneshot::channel::<String>();
    let server = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            let version = accept_until(
                &listener,
                &Newcomers::with_limit(ServerLog::Stderr("test"), MAX_NEWCOMERS),
                &state,
                async { replaced.await.unwrap() },
            )
            .await
            .unwrap();
            (version, listener)
        }
    });

    let (client, _notifications, closed) = connect_client(
        authorized_request(addr, &secret),
        HandshakeOptions::default(),
    )
    .await;
    let created = tokio::spawn(async move {
        client
            .request::<methods::SessionNew>(&session_new_params(ClientEnvironment::default()))
            .await
    });
    entered.await.unwrap();

    upgrade_tx.send("9.9.9".to_owned()).unwrap();
    let (version, listener) = server.await.unwrap();
    assert_eq!(version, "9.9.9");
    assert_eq!(listener.local_addr().unwrap(), addr);

    let settle = state.end.drain.settle(Duration::from_secs(30));
    tokio::pin!(settle);
    // The first poll begins the drain, which waits on the open WebSocket.
    assert!(futures_util::poll!(&mut settle).is_pending());
    release.send(()).unwrap();

    assert_eq!(
        created.await.unwrap().unwrap().session,
        SessionId::new("sess-1")
    );
    assert_eq!(
        closed.await.unwrap().close.map(|frame| frame.code),
        Some(CloseCode::Away)
    );
    assert_eq!(settle.await, 0);
}

/// `POST /pair` to the harness's bridge with `body`, as JSON, and `host` as
/// its `Host` when given: the status, the `Cache-Control` header, and the
/// body.
async fn post_pair(
    harness: &TestHarness,
    body: &serde_json::Value,
    host: Option<&str>,
) -> (StatusCode, Option<String>, String) {
    let mut request = crate::reqwest_client()
        .post(format!("http://{}/pair", harness.addr))
        .json(body);
    if let Some(host) = host {
        request = request.header(header::HOST, host);
    }
    let response = request.send().await.unwrap();
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    (response.status(), cache, response.text().await.unwrap())
}

/// A code minted in the harness's store at `now`, naming the device as
/// `name` says.
fn mint(harness: &TestHarness, name: DeviceName, now: u64) -> String {
    harness
        .accounts
        .update(|codes: &mut PairingCodeSet| codes.mint(name, now))
        .unwrap()
        .code
        .secret()
        .to_owned()
}

/// A pairing of a device calling itself "Matthew's iPhone", presenting `code`.
fn pairing_request(code: &str) -> serde_json::Value {
    serde_json::json!({"code": code, "device_name": "Matthew's iPhone", "platform": "ios"})
}

// Covers: a new device redeems a code for a token of its own, named for
// the device and answered `no-store`, which opens `/ws`.
// Owner: daemon_http::server pairing redeem.
#[tokio::test]
async fn a_redeemed_code_gives_a_token_that_opens_the_websocket() {
    let harness = TestHarness::start().await;
    let code = mint(&harness, DeviceName::FromDevice, unix_now());
    let (status, cache, body) = post_pair(&harness, &pairing_request(&code), None).await;
    assert_eq!(
        (status, cache.as_deref()),
        (StatusCode::OK, Some("no-store"))
    );
    let paired: PairResponse = serde_json::from_str(&body).unwrap();
    assert_eq!(paired.name, "Matthews-iPhone");
    let (client, _notifications, _) = connect_client(
        authorized_request(harness.addr, &paired.token),
        HandshakeOptions::default(),
    )
    .await;
    client
        .request::<methods::Status>(&StatusParams {})
        .await
        .unwrap();
    harness.stop().await;
}

// Covers: a code is refused once spent, which a replay or a second device
// would try (`403`), and once expired (`410`), each answer `no-store`.
// Owner: daemon_http::server pairing redeem.
#[tokio::test]
async fn a_spent_or_expired_code_is_refused() {
    let harness = TestHarness::start().await;
    let now = unix_now();
    let spent = mint(&harness, DeviceName::FromDevice, now);
    let stale = mint(&harness, DeviceName::FromDevice, now - 10 * 60);
    // The expired code first: any redeem that changes the codes prunes it.
    let expired = post_pair(&harness, &pairing_request(&stale), None).await;
    let first = post_pair(&harness, &pairing_request(&spent), None).await.0;
    assert_eq!(first, StatusCode::OK);
    let again = post_pair(&harness, &pairing_request(&spent), None).await;
    assert_eq!(
        [expired, again].map(|(status, cache, _)| (status, cache)),
        [
            (StatusCode::GONE, Some("no-store".to_owned())),
            (StatusCode::FORBIDDEN, Some("no-store".to_owned())),
        ]
    );
    harness.stop().await;
}

// Covers: a pairing naming a `Host` the bridge does not answer to is
// refused before its code is read, so the code stays good for the device.
// Owner: daemon_http::server pairing redeem.
#[tokio::test]
async fn a_pairing_from_an_unlisted_host_leaves_its_code_good() {
    let harness = TestHarness::start().await;
    let code = mint(&harness, DeviceName::FromDevice, unix_now());
    let request = pairing_request(&code);
    assert_eq!(
        [
            post_pair(&harness, &request, Some("evil.example.com"))
                .await
                .0,
            post_pair(&harness, &request, None).await.0,
        ],
        [StatusCode::FORBIDDEN, StatusCode::OK]
    );
    harness.stop().await;
}

// Covers: a code minted for a chosen name replaces the device that held
// it, at redeem and not before: the old device's open WebSocket keeps
// working until then, and closes with `Policy` at the next re-check after.
// Owner: daemon_http::server pairing redeem.
#[tokio::test]
async fn a_chosen_name_replaces_its_old_device_once_redeemed() {
    let harness = TestHarness::start().await;
    let code = mint(
        &harness,
        DeviceName::chosen("test-client".to_owned()).unwrap(),
        unix_now(),
    );
    let (old, _notifications, old_closed) = connect_client(
        authorized_request(harness.addr, &harness.secret),
        HandshakeOptions::default(),
    )
    .await;
    old.request::<methods::Status>(&StatusParams {})
        .await
        .unwrap();
    harness.token_changes.notify_waiters();
    old.request::<methods::Status>(&StatusParams {})
        .await
        .unwrap();

    let (status, _, body) = post_pair(
        &harness,
        &serde_json::json!({"code": code, "device_name": "anything"}),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let paired: PairResponse = serde_json::from_str(&body).unwrap();
    assert_eq!(paired.name, "test-client");
    harness.token_changes.notify_waiters();
    assert_eq!(
        old_closed.await.unwrap().close.map(|frame| frame.code),
        Some(CloseCode::Policy)
    );
    assert_eq!(harness.tokens(|tokens| tokens.tokens.len()), 1);
    harness.stop().await;
}

// Covers: `POST /pair` refuses what is not a pairing, a body that is not
// JSON, as a browser form would send, a body over 4 KiB, a GET, without
// spending anything.
// Owner: daemon_http::server pairing redeem.
#[tokio::test]
async fn a_request_that_is_not_a_pairing_is_refused() {
    let harness = TestHarness::start().await;
    let client = crate::reqwest_client();
    let url = format!("http://{}/pair", harness.addr);
    let code = mint(&harness, DeviceName::FromDevice, unix_now());
    let form = client
        .post(&url)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(format!("code={code}&device_name=x"))
        .send()
        .await
        .unwrap()
        .status();
    let get = client.get(&url).send().await.unwrap().status();
    let huge = client
        .post(&url)
        .json(&serde_json::json!({"code": code, "device_name": "x".repeat(5000)}))
        .send()
        .await
        .unwrap()
        .status();
    let missing = post_pair(&harness, &serde_json::json!({"code": code}), None)
        .await
        .0;
    assert_eq!(
        [form, get, huge, missing],
        [
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            StatusCode::METHOD_NOT_ALLOWED,
            StatusCode::BAD_REQUEST,
            StatusCode::BAD_REQUEST,
        ]
    );
    let good = post_pair(
        &harness,
        &serde_json::json!({"code": code, "device_name": "x"}),
        None,
    )
    .await
    .0;
    assert_eq!(good, StatusCode::OK);
    harness.stop().await;
}

// Covers: an open WebSocket records its token seen on its first check, and
// a re-check within LAST_SEEN_INTERVAL of that reads the tokens without
// writing them, so a WebSocket open for long does not rewrite the store at
// every re-check.
// Owner: daemon_http::server token re-check.
#[tokio::test(start_paused = true)]
async fn an_open_websocket_records_its_token_seen_at_most_once_a_minute() {
    let (accounts, _locks) = test_accounts();
    let secret = accounts
        .update(|tokens: &mut DaemonTokenSet| tokens.rotate("phone"))
        .unwrap()
        .secret()
        .to_owned();
    let loader = SharedTokenLoader::new(accounts.clone());
    let writes = Arc::clone(&loader.seen_writes);
    let changes = Arc::clone(&loader.changes);
    let checking = tokio::spawn(async move {
        super::until_cut_off(
            ServerLog::Stderr("test"),
            &loader,
            &secret,
            &Opener::Device("phone".to_owned(), "gen".to_owned()),
        )
        .await
    });
    let wait_for = |count: usize| {
        let writes = Arc::clone(&writes);
        async move {
            while writes.load(Ordering::SeqCst) < count {
                tokio::task::yield_now().await;
            }
        }
    };
    wait_for(1).await;
    let seen = |accounts: &Accounts| accounts.load::<DaemonTokenSet>().unwrap().tokens[0].last_seen;
    assert!(seen(&accounts).is_some());
    for _ in 0..5 {
        tokio::time::advance(super::RECHECK_INTERVAL).await;
        changes.notify_waiters();
        tokio::task::yield_now().await;
    }
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    tokio::time::advance(super::LAST_SEEN_INTERVAL).await;
    changes.notify_waiters();
    wait_for(2).await;
    checking.abort();
}

/// Presents a code `mint` makes in `POST path`, with the body `request` makes
/// of it, to a server that stops while the store has yet to take the code,
/// and that ends where it stands once its drain does, as an exit or a
/// re-execution ends it. Returns how much the drain left under way, and
/// whether the client got a whole answer with its token.
fn redeemed_as_the_server_stops(
    path: &str,
    mint: impl FnOnce(&mut PairingCodeSet) -> anyhow::Result<MintedCode>,
    request: impl FnOnce(String) -> serde_json::Value,
) -> (usize, bool) {
    // The server's tasks run only inside this runtime's `block_on`, so none
    // goes on once the drain ended.
    let server = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (store, accounts, locks) = CodesStore::accounts();
    identity::load_or_create(locks.path(), || "bridge".to_owned()).unwrap();
    let code = accounts.update(mint).unwrap().code.secret().to_owned();
    let harness = server.block_on(TestHarness::start_in(accounts, locks));
    let (reads, _) = store.reads_and_writes();
    let held = store.hold();

    let body = request(code).to_string();
    let mut client = std::net::TcpStream::connect(harness.addr).unwrap();
    write!(
        client,
        "POST {path} HTTP/1.1\r\nhost: localhost\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    server.block_on(async {
        tokio::time::timeout(Duration::from_secs(30), store.read_started(reads + 1))
            .await
            .expect("the redeem reaches the store");
    });
    let left = server.block_on(async {
        let settle = harness.state.end.drain.settle(Duration::from_secs(30));
        tokio::pin!(settle);
        assert!(futures_util::poll!(&mut settle).is_pending());
        drop(held);
        settle.await
    });
    drop(server);

    let mut answer = String::new();
    // A connection cut short may end in an error; what arrived says enough.
    let _ = client.read_to_string(&mut answer);
    let token = answer
        .split_once("\r\n\r\n")
        .and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(body).ok())
        .is_some_and(|answer| answer["token"].is_string());
    (left, token)
}

// Covers: a stop or an upgrade that begins while a code is redeemed waits
// until its answer is written, not only until the store spent the code, so
// the device or machine gets the token the code bought.
// Owner: daemon_http::server redeems + drain.
#[test]
fn a_stop_delivers_the_answer_to_a_redeem_under_way() {
    let pair = redeemed_as_the_server_stops(
        PAIR_ENDPOINT,
        |codes| codes.mint(DeviceName::FromDevice, unix_now()),
        |code| pairing_request(&code),
    );
    let link = redeemed_as_the_server_stops(
        LINK_ENDPOINT,
        |codes| codes.mint_link(unix_now()),
        |code| {
            serde_json::to_value(LinkRequest {
                code,
                machine: DaemonIdentity::new(
                    DaemonId::new("0b5e7c1e-3f0a-4c55-9d5b-6f1f2f9a7d10").unwrap(),
                    "laptop",
                ),
                features: link_features(),
            })
            .unwrap()
        },
    );
    assert_eq!(
        [("pair", pair), ("link", link)],
        [("pair", (0, true)), ("link", (0, true))]
    );
}

// Covers: a stop or an upgrade does not wait for a connection with no
// request under way, neither one that never sent any nor one kept alive
// after its answer.
// Owner: daemon_http::server connections + drain.
#[tokio::test]
async fn a_drain_does_not_wait_for_an_idle_connection() {
    let harness = TestHarness::start().await;
    // Accepted before the next one, whose answer shows both were.
    let _unused = tokio::net::TcpStream::connect(harness.addr).await.unwrap();
    let mut answered = tokio::net::TcpStream::connect(harness.addr).await.unwrap();
    answered
        .write_all(b"GET /nothing HTTP/1.1\r\nhost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut answer = Vec::new();
    while !answer.ends_with(b"not found") {
        assert_ne!(answered.read_buf(&mut answer).await.unwrap(), 0);
    }

    assert_eq!(
        harness
            .state
            .end
            .drain
            .settle(Duration::from_secs(30))
            .await,
        0
    );
    harness.stop().await;
}

/// Reads the set as [`SharedTokenLoader`] does, and says it changed once
/// for each `notify_one`, but never finishes recording a token seen, as
/// when another process holds the store's lock; `1` hears it began.
struct StuckSeenLoader(SharedTokenLoader, Arc<Notify>);

impl TokenLoader for StuckSeenLoader {
    fn load(&self) -> BoxFuture<anyhow::Result<DaemonTokenSet>> {
        self.0.load()
    }

    fn load_links(&self) -> BoxFuture<anyhow::Result<LinkSet>> {
        self.0.load_links()
    }

    fn changed(&self) -> BoxFuture<()> {
        self.0.changed()
    }

    fn seen(&self, _: &str) -> BoxFuture<anyhow::Result<()>> {
        self.1.notify_one();
        Box::pin(std::future::pending())
    }
}

// Covers: a revocation closes an open WebSocket at the next re-check even
// while recording its token seen is stuck, so a `rho daemon token` command
// holding the store's lock cannot keep a revoked device connected.
// Owner: daemon_http::server token re-check.
#[tokio::test]
async fn a_stuck_last_seen_write_does_not_hold_up_a_revocation() {
    let (accounts, _locks) = test_accounts();
    let secret = accounts
        .update(|tokens: &mut DaemonTokenSet| tokens.rotate("phone"))
        .unwrap()
        .secret()
        .to_owned();
    let seen = Arc::new(Notify::new());
    let loader = StuckSeenLoader(SharedTokenLoader::new(accounts.clone()), Arc::clone(&seen));
    let changes = Arc::clone(&loader.0.changes);
    let checking = tokio::spawn(async move {
        super::until_cut_off(
            ServerLog::Stderr("test"),
            &loader,
            &secret,
            &Opener::Device("phone".to_owned(), "gen".to_owned()),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(30), seen.notified())
        .await
        .expect("the first check records the token seen");

    accounts
        .update(|tokens: &mut DaemonTokenSet| Ok(tokens.revoke("phone")))
        .unwrap();
    // A permit the next wait for a change takes, whenever it starts.
    changes.notify_one();
    let close = tokio::time::timeout(Duration::from_secs(30), checking)
        .await
        .expect("the revoked token's WebSocket closes")
        .unwrap();
    assert_eq!(close.code, CloseCode::Policy);
}
