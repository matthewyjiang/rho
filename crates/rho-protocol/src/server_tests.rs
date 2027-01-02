use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;
use tokio::{
    io::{duplex, AsyncRead, AsyncWrite, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf},
    sync::{mpsc, oneshot, Notify},
    task::JoinHandle,
};

use super::*;
use crate::{
    browser_frames,
    display::{
        NotificationId, NotificationInfo, NotificationItem, NotificationOutcome,
        NotificationSubject, NotificationTone, NotificationUrgency,
    },
    jsonrpc, login_relay,
    methods::ReleaseChannel,
    serve_connection,
    server_host::{Caller, HostService},
    subscription, BrowserFrameSender, BrowserFrames, BuildSkew, Client, ClientEnvironment,
    ConfigWatch, DaemonNotification, ErrorCode, FrameError, FsService, JobWatch, LoginRelay,
    Message, MessageReader, ModelWatch, Notifications, ProtocolVersion, Published, Publisher,
    RefusedConnection, RequestId, Response, ShellService, StreamEvent, VersionFix, VersionMismatch,
    VersionRefusal, CLOSE_GRACE, PROTOCOL_VERSION,
};

/// Failure bound for each response a test waits for. The tests synchronize
/// on the responses themselves, never on time.
const RESPONSE_DEADLINE: Duration = Duration::from_secs(10);

fn test_status() -> DaemonStatus {
    DaemonStatus {
        pid: 1,
        version: "test".into(),
        protocol: PROTOCOL_VERSION,
        started_at: 0,
        uptime_secs: 0,
        jobs: 0,
        in_progress: 0,
        socket: "/tmp/rho-test.sock".into(),
        credential_store: CredentialStoreStatus {
            store: CredentialStoreKind::File,
            selected_by: StoreSelectedBy::Config,
            unreachable: None,
        },
        upgrade: None,
    }
}

fn test_info() -> DaemonInfo {
    DaemonInfo {
        version: "test".into(),
        pid: 1,
        build: BuildId::new("daemon build"),
    }
}

/// The error the test services that host no sessions answer a session
/// request with, so a test can tell a service's error from the protocol's.
fn no_such_session() -> RpcError {
    RpcError::new(ErrorCode::SessionNotFound, "no such session")
}

/// The methods a test service that hosts no sessions cannot leave to
/// [`Service`]'s defaults, which answer the rest.
macro_rules! hosts_no_sessions {
    () => {
        async fn restart(&self) {}

        async fn list_jobs(&self) -> JobListResponse {
            JobListResponse { jobs: Vec::new() }
        }
    };
}

/// What a restart costs a test service nobody uses.
const UNUSED: RestartCost = RestartCost {
    in_progress: 0,
    clients: 0,
};

/// The restart costs of a test service nobody uses.
macro_rules! nobody_uses_it {
    () => {
        fn refused_newer(&self, _: ProtocolVersion) -> RestartCost {
            UNUSED
        }

        fn skewed(&self, _: &ClientInfo, _: &BuildId) -> RestartCost {
            UNUSED
        }
    };
}

#[cfg(not(target_family = "wasm"))]
#[path = "upload_tests.rs"]
mod uploads;

#[path = "backlog_tests.rs"]
mod backlog;

#[path = "export_tests.rs"]
mod exports;

#[path = "closing_tests.rs"]
mod closing;

/// A handshake hook a service heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heard {
    Skewed,
    Hello,
}

/// Answers every request at once, reports that restarting it costs
/// `restart`, and records the handshake hooks it heard, in order.
struct FakeService {
    restart: RestartCost,
    heard: Mutex<Vec<Heard>>,
}

impl FakeService {
    fn costing(restart: RestartCost) -> Self {
        Self {
            restart,
            heard: Mutex::default(),
        }
    }
}

impl Service for FakeService {
    fn hello(&self, _: &ClientInfo) {
        self.heard.lock().unwrap().push(Heard::Hello);
    }

    fn refused_newer(&self, _: ProtocolVersion) -> RestartCost {
        self.restart
    }

    fn skewed(&self, _: &ClientInfo, _: &BuildId) -> RestartCost {
        self.heard.lock().unwrap().push(Heard::Skewed);
        self.restart
    }

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    async fn prompt_session(
        &self,
        _: SessionPromptParams,
    ) -> Result<SessionPromptResponse, RpcError> {
        Err(no_such_session())
    }

    async fn steer_session(&self, _: SessionSteerParams) -> Result<SessionSteerResponse, RpcError> {
        Err(no_such_session())
    }

    async fn answer_session(
        &self,
        _: SessionAnswerParams,
    ) -> Result<SessionAnswerResponse, RpcError> {
        Err(no_such_session())
    }

    async fn answer_question(
        &self,
        _: SessionAnswerQuestionParams,
    ) -> Result<SessionAnswerQuestionResponse, RpcError> {
        Err(no_such_session())
    }
}

impl SettingsService for FakeService {}

/// Panics in `status`, as a handler bug would.
struct PanickingService;

fn buggy_status() -> DaemonStatus {
    panic!("a status handler bug")
}

impl Service for PanickingService {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        buggy_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();
}

impl SettingsService for PanickingService {}

/// `status` answers only once the test releases it. `stop` resolves the
/// connection's shutdown (see [`GatedService::shutdown`]) and returns only
/// after the connection has seen it, so the stop is still in flight when the
/// connection begins to close.
#[derive(Default)]
struct GatedService {
    release_status: Notify,
    stop_requested: Notify,
    shutdown_seen: Notify,
}

impl GatedService {
    /// The `shutdown` future to serve with.
    async fn shutdown(self: Arc<Self>) {
        self.stop_requested.notified().await;
        self.shutdown_seen.notify_one();
    }
}

impl Service for GatedService {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        self.release_status.notified().await;
        test_status()
    }

    async fn stop(&self) {
        self.stop_requested.notify_one();
        self.shutdown_seen.notified().await;
    }

    hosts_no_sessions!();
}

impl SettingsService for GatedService {}

/// The hello of a frontend that answers its sessions' requests.
fn hello_line(id: i64, protocol: ProtocolVersion) -> String {
    hello_as(id, protocol, "frontend", &["answer"])
}

/// The hello of a client declaring `role` and `capabilities`.
fn hello_as(id: i64, protocol: ProtocolVersion, role: &str, capabilities: &[&str]) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": HELLO,
        "params": {
            "protocol": protocol,
            "client": {"name": "test", "version": "0"},
            "role": role,
            "capabilities": capabilities,
        },
    })
    .to_string()
}

/// The hello the bridge sends for paired device `device`'s connection.
fn device_hello(id: i64, device: &str) -> String {
    let mut hello: serde_json::Value =
        serde_json::from_str(&hello_line(id, PROTOCOL_VERSION)).unwrap();
    hello["params"]["bridge_device"] = serde_json::json!(device);
    hello.to_string()
}

/// The hello the bridge relays for a linked machine `peer`, declaring
/// `role` and `capabilities`.
fn linked_hello(role: &str, capabilities: &[&str], peer: serde_json::Value) -> String {
    let mut hello: serde_json::Value =
        serde_json::from_str(&hello_as(1, PROTOCOL_VERSION, role, capabilities)).unwrap();
    hello["params"]["bridge_peer"] = peer;
    hello.to_string()
}

/// The params of a `list` a front end on this machine asks
/// [`SESSION_CONTROL_ACT`] for, as the person.
fn a_local_act() -> serde_json::Value {
    serde_json::json!({
        "holder": {"kind": "local", "server": "4242-1a2b3c4d"},
        "grant": {"depth": 0, "access": "write", "workspaces": "any"},
        "limits": {"max_sessions": 10, "max_depth": 3},
        "environment": {},
        "action": "list",
        "arguments": {},
    })
}

fn request_line(id: i64, method: &str) -> String {
    serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method}).to_string()
}

fn request_with_params(id: i64, method: &str, params: serde_json::Value) -> String {
    serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

/// The id and what it answered, per response line.
type Outcome = (Option<RequestId>, Answered);

/// What one request's response says: `Ok(())` for a success, `Err(code)`
/// for an error.
type Answered = Result<(), Option<ErrorCode>>;

/// A refusal of a method the connection did not declare `answer` for.
const CAPABILITY_REQUIRED: Answered = Err(Some(ErrorCode::CapabilityRequired));

/// A dispatch case of a connection of `role` that declares `capabilities`
/// in its hello, which has id 1 and succeeds, then sends each request in
/// order, numbered from 2, so a case lists methods rather than ids and a
/// request added to it renumbers nothing.
fn numbered<'a>(
    name: &'a str,
    role: &str,
    capabilities: &[&str],
    requests: Vec<(&str, Option<serde_json::Value>, Answered)>,
) -> (&'a str, Vec<String>, Vec<Outcome>) {
    let mut lines = vec![hello_as(1, PROTOCOL_VERSION, role, capabilities)];
    let mut outcomes = vec![(Some(RequestId::Number(1)), Ok(()))];
    for (id, (method, params, outcome)) in (2..).zip(requests) {
        lines.push(match params {
            Some(params) => request_with_params(id, method, params),
            None => request_line(id, method),
        });
        outcomes.push((Some(RequestId::Number(id)), outcome));
    }
    (name, lines, outcomes)
}

async fn send_lines<W: AsyncWrite + Unpin>(write: &mut W, lines: &[String]) {
    for line in lines {
        write
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }
}

/// The next response's outcome, or `None` once the daemon closes the
/// connection.
async fn next_outcome<R: AsyncRead + Unpin>(reader: &mut MessageReader<R>) -> Option<Outcome> {
    let line = tokio::time::timeout(RESPONSE_DEADLINE, reader.read_line())
        .await
        .expect("the daemon answers or closes within RESPONSE_DEADLINE")
        .unwrap()?;
    let Message::Response(Response { id, outcome }) = Message::parse(&line).unwrap() else {
        panic!("expected a response");
    };
    Some((id, outcome.map(drop).map_err(|error| error.error_code())))
}

/// Sends `lines` to `service` on one connection, closes the client's write
/// half, and collects one outcome per response, in arrival order. Answers the
/// protocol gives in place arrive in read order, but a service call answers
/// whenever it completes, so a case that expects a fixed order makes at most
/// one service call, as its last request.
async fn exchange<Svc: Service + 'static>(service: Svc, lines: &[String]) -> Vec<Outcome> {
    let (client, server) = duplex(64 * 1024);
    let server = tokio::spawn(async move {
        let info = test_info();
        serve_connection(server, &info, Arc::new(service), std::future::pending()).await
    });
    let (read, mut write) = tokio::io::split(client);
    send_lines(&mut write, lines).await;
    write.shutdown().await.unwrap();

    let mut reader = MessageReader::new(read);
    let mut outcomes = Vec::new();
    while let Some(outcome) = next_outcome(&mut reader).await {
        outcomes.push(outcome);
    }
    server.await.unwrap().unwrap();
    outcomes
}

/// A linked machine's daemon id.
const PEER: &str = "6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d";

// Covers: the hello gate (nothing before hello, no second hello, a rejected
// hello leaves the connection unhandshaken), the capabilities a hello
// declares (#1780: answer and hold need `answer`, which an agent's role may
// not declare, and so does asking for surfaces), a linked machine's
// connection (an agent's, calling session control alone, its session calls
// reaching the host's `LinkedService`), session control for a front end on
// the daemon's own socket only, unknown methods, and recoverable parse
// errors that keep the connection open.
// Owner: protocol server dispatch.
#[tokio::test]
async fn dispatch_enforces_the_handshake_and_rejects_unknown_requests() {
    let id = |id| Some(RequestId::Number(id));
    let incompatible = ProtocolVersion::new(PROTOCOL_VERSION.major + 1, 0);
    let cases: Vec<(&str, Vec<String>, Vec<Outcome>)> = vec![
        numbered(
            "an agent cannot change or inherit child defaults but may still configure",
            "agent",
            &[],
            {
                use serde_json::json;
                let configure = |change, outcome| {
                    (SESSION_CONFIGURE, Some(json!({"session": "s", "change": change})), outcome)
                };
                vec![
                    configure(json!({"kind":"started_session_permission_mode"}), CAPABILITY_REQUIRED),
                    configure(json!({"kind":"started_session_model"}), CAPABILITY_REQUIRED),
                    configure(json!({"kind":"started_session_runtime", "runtime":"rho"}), CAPABILITY_REQUIRED),
                    configure(json!({"kind":"started_session_reasoning"}), CAPABILITY_REQUIRED),
                    (SESSION_STARTED_INHERIT, Some(json!({"session":"s"})), CAPABILITY_REQUIRED),
                    configure(json!({"kind":"permission_mode", "mode":"plan"}), Err(Some(ErrorCode::MethodNotFound))),
                ]
            },
        ),
        (
            "request before hello",
            vec![request_line(1, DAEMON_STATUS)],
            vec![(id(1), Err(Some(ErrorCode::HandshakeRequired)))],
        ),
        (
            "unknown method before hello",
            vec![request_line(1, "rho/bogus")],
            vec![(id(1), Err(Some(ErrorCode::HandshakeRequired)))],
        ),
        (
            "unknown method after hello",
            vec![
                hello_line(1, PROTOCOL_VERSION),
                request_line(2, "rho/bogus"),
                request_line(3, DAEMON_STATUS),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::MethodNotFound))),
                (id(3), Ok(())),
            ],
        ),
        (
            "second hello",
            vec![
                hello_line(1, PROTOCOL_VERSION),
                hello_line(2, PROTOCOL_VERSION),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::InvalidRequest))),
            ],
        ),
        (
            "incompatible hello stays unhandshaken",
            vec![hello_line(1, incompatible), request_line(2, DAEMON_STATUS)],
            vec![
                (id(1), Err(Some(ErrorCode::VersionMismatch))),
                (id(2), Err(Some(ErrorCode::HandshakeRequired))),
            ],
        ),
        (
            "a frontend declaring answer refused for its version may restart or update the daemon, and nothing else",
            vec![
                hello_line(1, incompatible),
                request_line(2, DAEMON_STATUS),
                request_line(3, DAEMON_RESTART),
            ],
            vec![
                (id(1), Err(Some(ErrorCode::VersionMismatch))),
                (id(2), Err(Some(ErrorCode::HandshakeRequired))),
                (id(3), Ok(())),
            ],
        ),
        (
            "a refused frontend's connection reads its streams",
            vec![
                hello_line(1, incompatible),
                request_with_params(
                    2,
                    HOST_STREAM_READ,
                    serde_json::json!({"stream": "1", "offset": 0, "max_bytes": 1}),
                ),
            ],
            vec![
                (id(1), Err(Some(ErrorCode::VersionMismatch))),
                (id(2), Err(Some(ErrorCode::InvalidParams))),
            ],
        ),
        (
            "a refused frontend that then sends an agent's hello may no longer restart the daemon",
            vec![
                hello_line(1, incompatible),
                hello_as(2, incompatible, "agent", &[]),
                request_line(3, DAEMON_RESTART),
            ],
            vec![
                (id(1), Err(Some(ErrorCode::VersionMismatch))),
                (id(2), Err(Some(ErrorCode::VersionMismatch))),
                (id(3), Err(Some(ErrorCode::HandshakeRequired))),
            ],
        ),
        (
            "a refused frontend whose next hello is accepted is ready",
            vec![
                hello_line(1, incompatible),
                hello_line(2, PROTOCOL_VERSION),
                request_line(3, DAEMON_STATUS),
            ],
            vec![
                (id(1), Err(Some(ErrorCode::VersionMismatch))),
                (id(2), Ok(())),
                (id(3), Ok(())),
            ],
        ),
        (
            "an agent refused for its version may not update or restart the daemon",
            vec![
                hello_as(1, incompatible, "agent", &[]),
                request_line(2, DAEMON_UPDATE),
                request_line(3, DAEMON_RESTART),
            ],
            vec![
                (id(1), Err(Some(ErrorCode::VersionMismatch))),
                (id(2), Err(Some(ErrorCode::HandshakeRequired))),
                (id(3), Err(Some(ErrorCode::HandshakeRequired))),
            ],
        ),
        (
            "an agent claiming answer refused for its version may not update the daemon",
            vec![
                hello_as(1, incompatible, "agent", &["answer"]),
                request_line(2, DAEMON_UPDATE),
            ],
            vec![
                (id(1), Err(Some(ErrorCode::VersionMismatch))),
                (id(2), Err(Some(ErrorCode::HandshakeRequired))),
            ],
        ),
        (
            "a frontend refused for its version that declared no answer may not restart the daemon",
            vec![
                hello_as(1, incompatible, "frontend", &[]),
                request_line(2, DAEMON_RESTART),
            ],
            vec![
                (id(1), Err(Some(ErrorCode::VersionMismatch))),
                (id(2), Err(Some(ErrorCode::HandshakeRequired))),
            ],
        ),
        (
            "invalid params",
            vec![request_line(1, HELLO)],
            vec![(id(1), Err(Some(ErrorCode::InvalidParams)))],
        ),
        (
            "a hello of another version is refused for its version, whatever else it holds",
            vec![request_with_params(
                1,
                HELLO,
                serde_json::json!({"protocol": incompatible, "client": {"later_shape": true}}),
            )],
            vec![(id(1), Err(Some(ErrorCode::VersionMismatch)))],
        ),
        (
            "session params are decoded and service errors pass through",
            vec![
                hello_line(1, PROTOCOL_VERSION),
                request_line(2, SESSION_PROMPT),
                request_with_params(
                    3,
                    SESSION_PROMPT,
                    serde_json::json!({
                        "session": "s",
                        "content": [{"type": "text", "text": "hi"}],
                        "environment": {},
                        "later_field": 1,
                    }),
                ),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::InvalidParams))),
                (id(3), Err(Some(ErrorCode::SessionNotFound))),
            ],
        ),
        (
            "a frontend that declared `answer` reaches the service with its answer",
            vec![
                hello_line(1, PROTOCOL_VERSION),
                request_with_params(
                    2,
                    SESSION_ANSWER,
                    serde_json::json!({
                        "session": "s",
                        "request": 1,
                        "answer": {"kind": "allow_once"},
                    }),
                ),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::SessionNotFound))),
            ],
        ),
        numbered(
            "an agent's connection may not call a method that needs `answer`, and keeps its other methods",
            "agent",
            &[],
            // Refusals at the gate are answered in read order; the one request
            // that passes it goes last, since a service call answers whenever
            // it completes. The double serves no sync method, so it refuses
            // the recipient request that the gate lets through.
            vec![
                (DEVICE_LIST, None, CAPABILITY_REQUIRED),
                (DEVICE_PAIR, None, CAPABILITY_REQUIRED),
                (DEVICE_PUSH_REGISTER, None, CAPABILITY_REQUIRED),
                (DEVICE_PUSH_RELOAD, None, CAPABILITY_REQUIRED),
                (DEVICE_PUSH_UNREGISTER, None, CAPABILITY_REQUIRED),
                (DEVICE_REVOKE, None, CAPABILITY_REQUIRED),
                (HOOKS_CONFIG_SET, None, CAPABILITY_REQUIRED),
                (HOOKS_FILE_SET, None, CAPABILITY_REQUIRED),
                (HOOKS_TRUST_SET, None, CAPABILITY_REQUIRED),
                (INSTRUCTIONS_FILE_SET, None, CAPABILITY_REQUIRED),
                (MODEL_PROMPTS_FILE_DELETE, None, CAPABILITY_REQUIRED),
                (MODEL_PROMPTS_FILE_SET, None, CAPABILITY_REQUIRED),
                (PROMPT_TEMPLATES_FILE_DELETE, None, CAPABILITY_REQUIRED),
                (PROMPT_TEMPLATES_FILE_SET, None, CAPABILITY_REQUIRED),
                (SKILLS_DELETE, None, CAPABILITY_REQUIRED),
                (SKILLS_FILE_SET, None, CAPABILITY_REQUIRED),
                (MCP_CONFIG_SET, None, CAPABILITY_REQUIRED),
                (LIMITS_READ, None, CAPABILITY_REQUIRED),
                (USAGE_HISTORY_READ, None, CAPABILITY_REQUIRED),
                (MCP_PROBE, None, CAPABILITY_REQUIRED),
                (SESSION_ANSWER, None, CAPABILITY_REQUIRED),
                (SESSION_EXPORT_BEGIN, None, CAPABILITY_REQUIRED),
                (SESSION_EXPORT_CLOSE, None, CAPABILITY_REQUIRED),
                (SESSION_EXPORT_READ, None, CAPABILITY_REQUIRED),
                (SESSION_HOLD, None, CAPABILITY_REQUIRED),
                (SHARED_FOLLOW, None, CAPABILITY_REQUIRED),
                (SHARED_GET, None, CAPABILITY_REQUIRED),
                (SHARED_ONLY_HERE, None, CAPABILITY_REQUIRED),
                (SHARED_SET, None, CAPABILITY_REQUIRED),
                (SHARED_START, None, CAPABILITY_REQUIRED),
                (SHARED_STOP, None, CAPABILITY_REQUIRED),
                (SYNC_COMPARE, None, CAPABILITY_REQUIRED),
                (SYNC_EXPORT, None, CAPABILITY_REQUIRED),
                (WORKTREE_DELETE, None, CAPABILITY_REQUIRED),
                (WORKTREE_LIST, None, CAPABILITY_REQUIRED),
                (SYNC_RECIPIENT, None, Err(Some(ErrorCode::MethodNotFound))),
            ],
        ),
        numbered(
            "an agent's connection may not drive a session's browser, and may watch it",
            "agent",
            &[],
            vec![
                (BROWSER_CLOSE, None, CAPABILITY_REQUIRED),
                (BROWSER_CONTROL, None, CAPABILITY_REQUIRED),
                (BROWSER_INPUT, None, CAPABILITY_REQUIRED),
                (BROWSER_NAVIGATE, None, CAPABILITY_REQUIRED),
                (BROWSER_TAB, None, CAPABILITY_REQUIRED),
                (BROWSER_VIEWPORT, None, CAPABILITY_REQUIRED),
                (
                    BROWSER_WATCH,
                    Some(watch_params()),
                    Err(Some(ErrorCode::MethodNotFound)),
                ),
            ],
        ),
        numbered(
            "an agent's connection may not make host calls",
            "agent",
            &[],
            vec![
                (HOST_INFO, None, CAPABILITY_REQUIRED),
                (HOST_STREAM_CLOSE, None, CAPABILITY_REQUIRED),
                (HOST_UPLOAD_BEGIN, None, CAPABILITY_REQUIRED),
                (HOST_UPLOAD_WRITE, None, CAPABILITY_REQUIRED),
                (HOST_UPLOAD_FINISH, None, CAPABILITY_REQUIRED),
                (HOST_UPLOAD_ABORT, None, CAPABILITY_REQUIRED),
                (HOST_STREAM_READ, None, CAPABILITY_REQUIRED),
                (FS_READ, None, CAPABILITY_REQUIRED),
                (FS_WRITE, None, CAPABILITY_REQUIRED),
                (GIT_DIFF, None, CAPABILITY_REQUIRED),
                (DAEMON_UPDATE, None, CAPABILITY_REQUIRED),
                (DAEMON_UPDATE_RESULT, None, CAPABILITY_REQUIRED),
                (DAEMON_UPDATE_CHECK, None, CAPABILITY_REQUIRED),
                (RUNTIME_INSTALL, None, CAPABILITY_REQUIRED),
                (RUNTIME_LOGIN, None, CAPABILITY_REQUIRED),
                (RUNTIME_LOGIN_CODE, None, CAPABILITY_REQUIRED),
                (RUNTIME_LOGOUT, None, CAPABILITY_REQUIRED),
                (RUNTIME_SIGN_IN_STATUS, None, CAPABILITY_REQUIRED),
                (FORGE_STATUS, None, CAPABILITY_REQUIRED),
                (FORGE_LIST, None, CAPABILITY_REQUIRED),
                // Above all a forge's own actions, which forge text an agent
                // reads could otherwise talk it into.
                (FORGE_ACT, Some(custom_act_params()), CAPABILITY_REQUIRED),
                (HOST_SHELL_OPEN, None, CAPABILITY_REQUIRED),
                (HOST_SHELL_INPUT, None, CAPABILITY_REQUIRED),
                (HOST_SHELL_RESIZE, None, CAPABILITY_REQUIRED),
                (HOST_SHELL_FOREGROUND, None, CAPABILITY_REQUIRED),
            ],
        ),
        (
            "an agent's connection may read a config table but not write one",
            vec![
                hello_as(1, PROTOCOL_VERSION, "agent", &[]),
                request_with_params(
                    2,
                    CONFIG_TABLE_SET,
                    serde_json::json!({"table": "providers", "revision": "absent", "changes": []}),
                ),
                request_with_params(3, CONFIG_TABLE_GET, serde_json::json!({"table": "providers"})),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::CapabilityRequired))),
                (id(3), Err(Some(ErrorCode::MethodNotFound))),
            ],
        ),
        (
            "an agent's connection reaches the service with a question's answer, never an approval's",
            // The refused answer goes first: a request that fails to decode is
            // answered before the service's answer to an earlier one.
            vec![
                hello_as(1, PROTOCOL_VERSION, "agent", &[]),
                request_with_params(
                    2,
                    SESSION_ANSWER_QUESTION,
                    serde_json::json!({
                        "session": "s",
                        "request": 1,
                        "answer": {"kind": "allow_once"},
                        "by": "p",
                    }),
                ),
                request_with_params(
                    3,
                    SESSION_ANSWER_QUESTION,
                    serde_json::json!({
                        "session": "s",
                        "request": 1,
                        "answer": {"kind": "answers", "answers": {"q": ["yes"]}},
                        "by": "p",
                    }),
                ),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::InvalidParams))),
                (id(3), Err(Some(ErrorCode::SessionNotFound))),
            ],
        ),
        (
            "a frontend that declared no capability may not answer",
            vec![
                hello_as(1, PROTOCOL_VERSION, "frontend", &[]),
                request_line(2, SESSION_ANSWER),
                request_line(3, HOST_UPLOAD_BEGIN),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::CapabilityRequired))),
                (id(3), Err(Some(ErrorCode::CapabilityRequired))),
            ],
        ),
        (
            "only a connection that declared `answer` may ask for surfaces",
            vec![
                hello_as(1, PROTOCOL_VERSION, "frontend", &[]),
                request_with_params(
                    2,
                    SESSION_NEW,
                    serde_json::json!({
                        "cwd": "/",
                        "environment": {},
                        "setup": {"surfaces": "drawn"},
                    }),
                ),
                request_with_params(
                    3,
                    SESSION_ATTACH,
                    serde_json::json!({
                        "session": "s",
                        "environment": {},
                        "setup": {"surfaces": "drawn"},
                    }),
                ),
                request_with_params(
                    4,
                    SESSION_FORK,
                    serde_json::json!({
                        "session": "s",
                        "environment": {},
                        "setup": {"surfaces": "drawn"},
                    }),
                ),
                request_with_params(
                    5,
                    SESSION_NEW,
                    serde_json::json!({"cwd": "/", "environment": {}}),
                ),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::CapabilityRequired))),
                (id(3), Err(Some(ErrorCode::CapabilityRequired))),
                (id(4), Err(Some(ErrorCode::CapabilityRequired))),
                (id(5), Err(Some(ErrorCode::MethodNotFound))),
            ],
        ),
        (
            "a frontend that declared `answer` asks for surfaces and reaches the service",
            vec![
                hello_line(1, PROTOCOL_VERSION),
                request_with_params(
                    2,
                    SESSION_NEW,
                    serde_json::json!({
                        "cwd": "/",
                        "environment": {},
                        "setup": {"surfaces": "drawn"},
                    }),
                ),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::MethodNotFound))),
            ],
        ),
        (
            "an agent's hello may not declare `answer`, and is not accepted",
            vec![
                hello_as(1, PROTOCOL_VERSION, "agent", &["answer"]),
                request_line(2, DAEMON_STATUS),
            ],
            vec![
                (id(1), Err(Some(ErrorCode::InvalidParams))),
                (id(2), Err(Some(ErrorCode::HandshakeRequired))),
            ],
        ),
        (
            "a linked machine's connection calls session control alone, which a host that lets no linked machine refuses",
            vec![
                linked_hello("agent", &[], serde_json::json!({"id": PEER, "name": "mac"})),
                request_line(2, DAEMON_STATUS),
                request_with_params(3, DEVICE_PAIR, serde_json::json!({})),
                request_with_params(4, SESSION_DETACH, serde_json::json!({"session": "s"})),
                request_with_params(5, SESSION_CONTROL_ACT, a_local_act()),
                request_line(6, MCP_GET),
                request_line(9, LIMITS_READ),
                request_line(10, USAGE_HISTORY_READ),
                request_line(30, WORKTREE_LIST),
                request_line(31, WORKTREE_DELETE),
                request_line(8, HOST_UPLOAD_WRITE),
                request_line(11, INSTRUCTIONS_FILE_GET),
                request_line(12, INSTRUCTIONS_FILE_SET),
                request_line(13, PROMPT_TEMPLATES_LIST),
                request_line(14, PROMPT_TEMPLATES_FILE_SET),
                request_line(15, PROMPT_TEMPLATES_FILE_DELETE),
                request_line(16, MODEL_PROMPTS_LIST),
                request_line(17, MODEL_PROMPTS_FILE_SET),
                request_line(18, MODEL_PROMPTS_FILE_DELETE),
                request_line(19, SKILLS_LIST),
                request_line(20, SKILLS_FILE_GET),
                request_line(21, SKILLS_FILE_SET),
                request_line(22, SKILLS_DELETE),
                request_line(32, RUNTIME_LOGOUT),
                request_line(23, SHARED_FOLLOW),
                request_with_params(
                    7,
                    SESSION_NEW,
                    serde_json::json!({"cwd": "/", "environment": {}}),
                ),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(3), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(4), Ok(())),
                (id(5), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(6), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(9), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(10), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(30), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(31), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(8), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(11), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(12), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(13), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(14), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(15), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(16), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(17), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(18), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(19), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(20), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(21), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(22), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(32), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(23), Err(Some(ErrorCode::NotForLinkedMachines))),
                (id(7), Err(Some(ErrorCode::NotForLinkedMachines))),
            ],
        ),
        (
            "session control for a front end reaches the service from a connection on the daemon's own socket",
            vec![
                hello_as(1, PROTOCOL_VERSION, "agent", &[]),
                request_with_params(2, SESSION_CONTROL_ACT, a_local_act()),
            ],
            vec![(id(1), Ok(())), (id(2), Err(Some(ErrorCode::MethodNotFound)))],
        ),
        (
            "another machine's history is for its links alone, not a client on the daemon's own socket",
            vec![
                hello_line(1, PROTOCOL_VERSION),
                request_with_params(2, SESSION_EVIDENCE, serde_json::json!({"arguments": {}})),
            ],
            vec![(id(1), Ok(())), (id(2), Err(Some(ErrorCode::MethodNotFound)))],
        ),
        (
            "nor a device's connection through the bridge",
            vec![
                device_hello(1, "phone"),
                request_with_params(2, SESSION_EVIDENCE, serde_json::json!({"arguments": {}})),
            ],
            vec![(id(1), Ok(())), (id(2), Err(Some(ErrorCode::MethodNotFound)))],
        ),
        (
            "history takes a fixed preset, not custom bounds; unsupported is not empty",
            vec![
                device_hello(1, "phone"),
                request_with_params(2, USAGE_HISTORY_READ, serde_json::json!({"period":"all"})),
                request_with_params(3, USAGE_HISTORY_READ, serde_json::json!({"period":"days7", "start":1})),
                request_with_params(5, USAGE_HISTORY_READ, serde_json::json!(["days7"])),
                request_with_params(6, USAGE_HISTORY_READ, serde_json::json!({"period":{"days7":null}})),
                request_with_params(4, USAGE_HISTORY_READ, serde_json::json!({"period":"days7"})),
            ],
            vec![
                (id(1), Ok(())),
                (id(2), Err(Some(ErrorCode::InvalidParams))),
                (id(3), Err(Some(ErrorCode::InvalidParams))),
                (id(5), Err(Some(ErrorCode::InvalidParams))),
                (id(6), Err(Some(ErrorCode::InvalidParams))),
                (id(4), Err(Some(ErrorCode::MethodNotFound))),
            ],
        ),
        (
            "a service without device limits never serves local quota to a paired frontend",
            vec![
                device_hello(1, "phone"),
                request_with_params(2, LIMITS_READ, serde_json::json!({"scope":"stored"})),
                request_with_params(3, LIMITS_READ, serde_json::json!({"scope":"stored", "include_direct":true})),
            ],
            vec![(id(1), Ok(())), (id(2), Err(Some(ErrorCode::LocalOnly))), (id(3), Err(Some(ErrorCode::LocalOnly)))],
        ),
        (
            "a device's connection through the bridge may not ask for session control as a front end",
            vec![
                device_hello(1, "phone"),
                request_with_params(2, SESSION_CONTROL_ACT, a_local_act()),
            ],
            vec![(id(1), Ok(())), (id(2), Err(Some(ErrorCode::LocalOnly)))],
        ),
        (
            "a device's connection through the bridge reads the MCP server's status, which a host that keeps none answers as unknown",
            vec![
                device_hello(1, "phone"),
                request_line(2, MCP_GET),
            ],
            vec![(id(1), Ok(())), (id(2), Err(Some(ErrorCode::MethodNotFound)))],
        ),
        (
            "a linked machine's hello is an agent's with no capability, or is not accepted",
            vec![
                linked_hello("frontend", &["answer"], serde_json::json!({"id": PEER, "name": "mac"})),
                request_line(2, DAEMON_STATUS),
            ],
            vec![
                (id(1), Err(Some(ErrorCode::InvalidParams))),
                (id(2), Err(Some(ErrorCode::HandshakeRequired))),
            ],
        ),
        (
            "a hello whose bridge_peer is null names no linked machine",
            vec![
                linked_hello("frontend", &["answer"], serde_json::Value::Null),
                request_line(2, DAEMON_STATUS),
            ],
            vec![(id(1), Ok(())), (id(2), Ok(()))],
        ),
        (
            "a hello naming a linked machine the daemon cannot read is not accepted",
            vec![linked_hello("agent", &[], serde_json::json!("mac"))],
            vec![(id(1), Err(Some(ErrorCode::InvalidParams)))],
        ),
        (
            "a hello must declare its role",
            vec![request_with_params(
                1,
                HELLO,
                serde_json::json!({
                    "protocol": PROTOCOL_VERSION,
                    "client": {"name": "test", "version": "0"},
                }),
            )],
            vec![(id(1), Err(Some(ErrorCode::InvalidParams)))],
        ),
        (
            "detach answers although nothing is attached",
            vec![
                hello_line(1, PROTOCOL_VERSION),
                request_with_params(2, SESSION_DETACH, serde_json::json!({"session": "s"})),
            ],
            vec![(id(1), Ok(())), (id(2), Ok(()))],
        ),
        (
            "a browser control naming a driver the daemon does not know is refused",
            vec![
                hello_line(1, PROTOCOL_VERSION),
                request_with_params(
                    2,
                    BROWSER_CONTROL,
                    serde_json::json!({"session": "s", "driver": "pilot"}),
                ),
            ],
            vec![(id(1), Ok(())), (id(2), Err(Some(ErrorCode::InvalidParams)))],
        ),
        (
            "parse errors keep the connection open",
            vec![
                "not json".into(),
                r#"{"jsonrpc":"1.0","id":4,"method":"rho/hello"}"#.into(),
                hello_line(5, PROTOCOL_VERSION),
            ],
            vec![
                (None, Err(Some(ErrorCode::ParseError))),
                (id(4), Err(Some(ErrorCode::InvalidRequest))),
                (id(5), Ok(())),
            ],
        ),
    ];
    for (name, lines, expected) in cases {
        let service = FakeService::costing(UNUSED);
        assert_eq!(exchange(service, &lines).await, expected, "{name}");
    }
}

/// Implements only what every [`Service`] must, leaving each fallible
/// method, and every settings method, to its default.
struct DefaultsService;

impl Service for DefaultsService {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();
}

impl SettingsService for DefaultsService {}

// Covers: a service that overrides none of its fallible methods answers each
// as not supported, whichever path serves it: a plain call, an attach, a
// login, a settings or model read, or a browser watch or call; and the
// connection keeps serving after.
// Owner: Service defaults.
#[tokio::test]
async fn a_method_the_service_leaves_to_its_default_is_not_supported() {
    let not_supported = Err(Some(ErrorCode::MethodNotFound));
    let lines = [
        hello_line(1, PROTOCOL_VERSION),
        request_with_params(2, SESSION_LIST, serde_json::json!({})),
        request_with_params(
            3,
            SESSION_ATTACH,
            serde_json::json!({"session": "s", "environment": {}}),
        ),
        request_with_params(
            4,
            AUTH_LOGIN,
            serde_json::json!({"auth": "a", "environment": {}}),
        ),
        request_with_params(
            5,
            CONFIG_GET,
            serde_json::json!({"namespace": {"kind": "agent"}}),
        ),
        request_with_params(6, MODEL_LIST, serde_json::json!({"environment": {}})),
        request_line(7, DAEMON_STATUS),
        request_line(8, DAEMON_REPLACE),
        request_with_params(9, BROWSER_WATCH, watch_params()),
        request_with_params(
            10,
            BROWSER_FRAME_ACK,
            serde_json::json!({"watch": "w1", "seq": 1}),
        ),
        request_line(11, HOST_INFO),
        request_with_params(12, FS_IS_FILE, serde_json::json!({"paths": []})),
        request_with_params(
            13,
            GIT_REPOS,
            serde_json::json!({"folders": [], "icon_candidates": []}),
        ),
        request_with_params(
            14,
            HOST_SHELL_OPEN,
            serde_json::json!({"cwd": "/", "term": "xterm", "columns": 80, "rows": 24}),
        ),
    ];

    let mut outcomes = exchange(DefaultsService, &lines).await;
    // Service calls answer as they complete, in any order.
    outcomes.sort_by_key(|(id, _)| match id {
        Some(RequestId::Number(id)) => *id,
        other => panic!("unexpected response id {other:?}"),
    });

    let id = |id| Some(RequestId::Number(id));
    assert_eq!(
        outcomes,
        vec![
            (id(1), Ok(())),
            (id(2), not_supported),
            (id(3), not_supported),
            (id(4), not_supported),
            (id(5), not_supported),
            (id(6), not_supported),
            (id(7), Ok(())),
            (id(8), not_supported),
            (id(9), not_supported),
            (id(10), not_supported),
            (id(11), not_supported),
            (id(12), not_supported),
            (id(13), not_supported),
            (id(14), not_supported),
        ]
    );
}

// Covers: a service that reads only a method's params refuses what it
// would drop rather than act without it: a steer's attachments or turn, an
// answer's fingerprint, which it would take unchecked. It still passes on
// a request without them.
// Owner: Service defaults.
#[tokio::test]
async fn a_service_that_reads_only_the_params_refuses_what_it_would_drop() {
    let image =
        serde_json::json!({"type": "image", "mime_type": "image/png", "data": "iVBORw0KGgo="});
    let lines = [
        hello_line(1, PROTOCOL_VERSION),
        request_with_params(
            2,
            SESSION_STEER,
            serde_json::json!({"session": "s", "text": "look", "attachments": [image]}),
        ),
        request_with_params(
            3,
            SESSION_STEER,
            serde_json::json!({"session": "s", "text": "go on"}),
        ),
        request_with_params(
            4,
            SESSION_ANSWER,
            serde_json::json!({"session": "s", "request": 7, "answer": {"kind": "allow_once"}, "fingerprint": "EcYTbjOkUQSGXUGCQXDDTg"}),
        ),
        request_with_params(
            5,
            SESSION_ANSWER,
            serde_json::json!({"session": "s", "request": 7, "answer": {"kind": "allow_once"}}),
        ),
        request_with_params(
            6,
            SESSION_STEER,
            serde_json::json!({"session": "s", "text": "go on", "expected_turn": "t"}),
        ),
    ];

    let mut outcomes = exchange(FakeService::costing(UNUSED), &lines).await;
    outcomes.sort_by_key(|(id, _)| match id {
        Some(RequestId::Number(id)) => *id,
        other => panic!("unexpected response id {other:?}"),
    });

    let id = |id| Some(RequestId::Number(id));
    assert_eq!(
        outcomes,
        vec![
            (id(1), Ok(())),
            (id(2), Err(Some(ErrorCode::InvalidParams))),
            (id(3), Err(Some(ErrorCode::SessionNotFound))),
            (id(4), Err(Some(ErrorCode::InvalidParams))),
            (id(5), Err(Some(ErrorCode::SessionNotFound))),
            (id(6), Err(Some(ErrorCode::InvalidParams))),
        ]
    );
}

/// Records who made each host call that reaches it, and answers
/// `rho/host/info` after opening a stream that carries `hello`, as a host
/// call that reads a file would.
#[derive(Default)]
struct HostingService {
    callers: Mutex<Vec<ClientInfo>>,
    /// The releases each check, then each update, asked for, in order.
    channels: Mutex<Vec<Option<ReleaseChannel>>>,
}

impl Service for HostingService {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    fn features(&self) -> BTreeSet<DaemonFeature> {
        BTreeSet::from([
            DaemonFeature::DaemonUpdate,
            DaemonFeature::DaemonUpdateCheck,
            DaemonFeature::ReleaseChannels,
            DaemonFeature::Host,
        ])
    }

    fn host(&self) -> &impl HostService {
        self
    }
}

impl SettingsService for HostingService {}

impl HostService for HostingService {
    async fn export_session(
        &self,
        _: Caller,
        _: SessionExportBeginParams,
    ) -> Result<crate::TranscriptStream, RpcError> {
        std::future::pending().await
    }

    async fn host_info(&self, caller: Caller, _: HostInfoParams) -> Result<HostInfo, RpcError> {
        let mut stream = caller.open_stream()?;
        tokio::spawn(async move {
            // A test that never reads the stream may close the connection
            // first.
            if stream.write(b"hello".to_vec()).await.is_ok() {
                stream.finish();
            }
        });
        self.callers.lock().unwrap().push(caller.client);
        Ok(hosting_machine())
    }

    fn fs(&self) -> &impl FsService {
        self
    }

    async fn update(
        &self,
        caller: Caller,
        params: DaemonUpdateParams,
    ) -> Result<DaemonUpdateResponse, RpcError> {
        self.channels.lock().unwrap().push(params.channel);
        let mut stream = caller.open_stream()?;
        let progress = stream.id().clone();
        tokio::spawn(async move {
            stream.write(b"updating".to_vec()).await.unwrap();
            stream.finish();
        });
        Ok(DaemonUpdateResponse::new(progress, "0.0.1"))
    }

    async fn update_check(
        &self,
        _: Caller,
        params: DaemonUpdateCheckParams,
    ) -> Result<DaemonUpdateCheck, RpcError> {
        self.channels.lock().unwrap().push(params.channel);
        Ok(DaemonUpdateCheck::available(
            "0.0.1",
            "0.0.2",
            UpdateMethod::Pacman,
            "sudo pacman -Sy rho",
            /*needs_terminal*/ true,
        ))
    }
}

/// The machine [`HostingService`] answers `rho/host/info` with.
fn hosting_machine() -> HostInfo {
    HostInfo::new(
        HostPath::new("/home/me"),
        HostPath::new("/home/me/.rho"),
        ClientEnvironment::default(),
    )
}

impl FsService for HostingService {
    async fn is_file(
        &self,
        _: Caller,
        params: FsIsFileParams,
    ) -> Result<FsIsFileResponse, RpcError> {
        Ok(FsIsFileResponse::new(vec![true; params.paths.len()]))
    }

    async fn make_folder(
        &self,
        caller: Caller,
        _: FsMakeFolderParams,
    ) -> Result<FsMakeFolderResponse, RpcError> {
        let _stream = caller.open_stream()?;
        Err(RpcError::new(ErrorCode::HostCallFailed, "Couldn't make it"))
    }
}

// Covers: an `rho/fs/*` call reaches the fs service the host hands out, and
// one that fails after opening a stream closes it, since the client never
// learns its id. Owner: protocol server dispatch.
#[tokio::test]
async fn an_fs_call_reaches_the_host_and_a_failed_one_closes_its_stream() {
    let (client, server) = duplex(64 * 1024);
    let server = tokio::spawn(async move {
        let service = Arc::new(HostingService::default());
        serve_connection(server, &test_info(), service, std::future::pending()).await
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = MessageReader::new(read);
    let id = |id| Some(RequestId::Number(id));
    send_lines(
        &mut write,
        &[
            hello_line(1, PROTOCOL_VERSION),
            request_with_params(2, FS_IS_FILE, serde_json::json!({"paths": ["/a"]})),
            request_with_params(3, FS_MAKE_FOLDER, serde_json::json!({"parent": "/b"})),
        ],
    )
    .await;
    let mut outcomes = vec![
        next_outcome(&mut reader).await,
        next_outcome(&mut reader).await,
        next_outcome(&mut reader).await,
    ];
    outcomes.sort_by_key(|outcome| format!("{:?}", outcome.as_ref().map(|(id, _)| id)));
    assert_eq!(
        outcomes,
        vec![
            Some((id(1), Ok(()))),
            Some((id(2), Ok(()))),
            Some((id(3), Err(Some(ErrorCode::HostCallFailed)))),
        ]
    );

    // The failed call opened the connection's first stream.
    send_lines(
        &mut write,
        &[request_with_params(
            4,
            HOST_STREAM_READ,
            serde_json::json!({"stream": "1", "offset": 0, "max_bytes": 100}),
        )],
    )
    .await;
    assert_eq!(
        next_outcome(&mut reader).await,
        Some((id(4), Err(Some(ErrorCode::InvalidParams))))
    );
    write.shutdown().await.unwrap();
    server.await.unwrap().unwrap();
}

// Covers: a host call reaches the service's host with the client its
// connection's hello named, and the stream it opened reads out through
// that connection, which refuses a read asking for no bytes.
// Owner: protocol server dispatch.
#[tokio::test]
async fn a_host_call_reaches_the_host_and_its_stream_reads_out() {
    let service = Arc::new(HostingService::default());
    let (client, server) = duplex(64 * 1024);
    let serving = Arc::clone(&service);
    let server = tokio::spawn(async move {
        serve_connection(server, &test_info(), serving, std::future::pending()).await
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = MessageReader::new(read);
    let id = |id| Some(RequestId::Number(id));
    send_lines(
        &mut write,
        &[hello_line(1, PROTOCOL_VERSION), request_line(2, HOST_INFO)],
    )
    .await;
    assert_eq!(next_outcome(&mut reader).await, Some((id(1), Ok(()))));
    assert_eq!(next_outcome(&mut reader).await, Some((id(2), Ok(()))));

    // A connection numbers its streams from 1.
    send_lines(
        &mut write,
        &[
            request_with_params(
                3,
                HOST_STREAM_READ,
                serde_json::json!({"stream": "1", "offset": 0, "max_bytes": 0}),
            ),
            request_with_params(
                4,
                HOST_STREAM_READ,
                serde_json::json!({"stream": "1", "offset": 0, "max_bytes": 100}),
            ),
        ],
    )
    .await;
    assert_eq!(
        next_outcome(&mut reader).await,
        Some((id(3), Err(Some(ErrorCode::InvalidParams))))
    );
    let line = reader.read_line().await.unwrap().unwrap();
    let Message::Response(Response {
        id: read_id,
        outcome,
    }) = Message::parse(&line).unwrap()
    else {
        panic!("expected a response");
    };
    write.shutdown().await.unwrap();
    server.await.unwrap().unwrap();

    assert_eq!(read_id, id(4));
    assert_eq!(
        outcome.unwrap(),
        serde_json::json!({"data": "aGVsbG8=", "end": {"kind": "done"}, "offset": 0})
    );
    let client = ClientInfo {
        name: "test".to_owned(),
        version: "0".to_owned(),
    };
    assert_eq!(*service.callers.lock().unwrap(), vec![client]);
}

// Covers: a person's frontend refused for its version starts an update on
// that connection and reads its progress there while it runs, and a
// `restart` the daemon does not know is refused before the host hears it.
// Owner: protocol server handshake.
#[tokio::test]
async fn a_refused_frontend_reads_the_progress_of_the_update_it_started() {
    let incompatible = ProtocolVersion::new(PROTOCOL_VERSION.major + 1, 0);
    let (client, server) = duplex(64 * 1024);
    let server = tokio::spawn(async move {
        let service = Arc::new(HostingService::default());
        serve_connection(server, &test_info(), service, std::future::pending()).await
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = MessageReader::new(read);
    let id = |id| Some(RequestId::Number(id));
    send_lines(
        &mut write,
        &[
            hello_line(1, incompatible),
            request_with_params(2, DAEMON_UPDATE, serde_json::json!({"restart": "someday"})),
            request_line(3, DAEMON_UPDATE),
        ],
    )
    .await;
    assert_eq!(
        next_outcome(&mut reader).await,
        Some((id(1), Err(Some(ErrorCode::VersionMismatch))))
    );
    assert_eq!(
        next_outcome(&mut reader).await,
        Some((id(2), Err(Some(ErrorCode::InvalidParams))))
    );
    assert_eq!(next_outcome(&mut reader).await, Some((id(3), Ok(()))));

    // The update opened the connection's first stream.
    send_lines(
        &mut write,
        &[request_with_params(
            4,
            HOST_STREAM_READ,
            serde_json::json!({"stream": "1", "offset": 0, "max_bytes": 100}),
        )],
    )
    .await;
    let line = reader.read_line().await.unwrap().unwrap();
    let Message::Response(Response {
        id: read_id,
        outcome,
    }) = Message::parse(&line).unwrap()
    else {
        panic!("expected a response");
    };
    write.shutdown().await.unwrap();
    server.await.unwrap().unwrap();

    assert_eq!(read_id, id(4));
    assert_eq!(
        outcome.unwrap(),
        serde_json::json!({"data": "dXBkYXRpbmc=", "end": {"kind": "done"}, "offset": 0})
    );
}

// Covers: a daemon naming `daemon_update_check` tells a person's frontend
// it refused for its version that the connection serves checking for an
// update, and answers the check there with the host's report, in the field
// names `rho update --check --json` prints.
// Owner: protocol server handshake.
#[tokio::test]
async fn a_refused_frontend_checks_for_an_update() {
    let incompatible = ProtocolVersion::new(PROTOCOL_VERSION.major + 1, 0);
    let (client, server) = duplex(64 * 1024);
    let server = tokio::spawn(async move {
        let service = Arc::new(HostingService::default());
        serve_connection(server, &test_info(), service, std::future::pending()).await
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = MessageReader::new(read);
    send_lines(
        &mut write,
        &[
            hello_line(1, incompatible),
            request_line(2, DAEMON_UPDATE_CHECK),
        ],
    )
    .await;
    let mut outcomes = Vec::new();
    for _ in 0..2 {
        let line = tokio::time::timeout(RESPONSE_DEADLINE, reader.read_line())
            .await
            .expect("the daemon answers within RESPONSE_DEADLINE")
            .unwrap()
            .unwrap();
        let Message::Response(Response { outcome, .. }) = Message::parse(&line).unwrap() else {
            panic!("expected a response");
        };
        outcomes.push(outcome);
    }
    write.shutdown().await.unwrap();
    server.await.unwrap().unwrap();

    let refusal: VersionRefusal =
        serde_json::from_value(outcomes[0].clone().unwrap_err().data.unwrap()).unwrap();
    assert_eq!(
        refusal.connection,
        Some(
            RefusedConnection::new(true, true)
                .with_update_check(true)
                .with_release_channels(true)
        )
    );
    assert_eq!(
        outcomes[1].clone().unwrap(),
        serde_json::json!({
            "current": "0.0.1",
            "latest": "0.0.2",
            "update_available": true,
            "method": "pacman",
            "command": "sudo pacman -Sy rho",
            "needs_terminal": true,
        })
    );
}

// Covers: a person's frontend on Stable, which speaks 0.1, puts a daemon of
// the beta back: the refusal says the connection takes a release, and the
// check and the update there reach the host with Stable.
// Owner: protocol server handshake.
#[tokio::test]
async fn a_refused_older_frontend_switches_the_daemon_to_stable() {
    let stable = ProtocolVersion::new(0, 1);
    let (client, server) = duplex(64 * 1024);
    let service = Arc::new(HostingService::default());
    let server = tokio::spawn({
        let service = Arc::clone(&service);
        async move { serve_connection(server, &test_info(), service, std::future::pending()).await }
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = MessageReader::new(read);
    let to_stable = serde_json::json!({"channel": "stable"});
    send_lines(&mut write, &[hello_line(1, stable)]).await;
    let line = reader.read_line().await.unwrap().unwrap();
    let Message::Response(Response { outcome, .. }) = Message::parse(&line).unwrap() else {
        panic!("expected a response");
    };
    let refusal: VersionRefusal =
        serde_json::from_value(outcome.unwrap_err().data.unwrap()).unwrap();
    let mut served = Vec::new();
    for (id, method) in [(2, DAEMON_UPDATE_CHECK), (3, DAEMON_UPDATE)] {
        let request = request_with_params(id, method, to_stable.clone());
        send_lines(&mut write, &[request]).await;
        served.push(next_outcome(&mut reader).await);
    }
    write.shutdown().await.unwrap();
    server.await.unwrap().unwrap();

    assert_eq!(
        refusal,
        VersionRefusal::new(
            VersionMismatch {
                daemon: PROTOCOL_VERSION,
                client: stable,
                fix: VersionFix::UpdateClient,
                restart: None,
            },
            Some(
                RefusedConnection::new(/*update*/ true, /*restart*/ true)
                    .with_update_check(true)
                    .with_release_channels(true)
            ),
        )
    );
    let id = |id| Some(RequestId::Number(id));
    assert_eq!(served, vec![Some((id(2), Ok(()))), Some((id(3), Ok(())))]);
    assert_eq!(
        *service.channels.lock().unwrap(),
        vec![Some(ReleaseChannel::Stable); 2]
    );
}

/// Records the shell input and resizes that reach it, in order.
struct ShellRecorder {
    seen: Mutex<Vec<String>>,
    /// The output streams of the shells it opened, kept open.
    shells: Mutex<Vec<crate::HostStreamWriter>>,
}

impl ShellRecorder {
    fn new() -> Self {
        Self {
            seen: Mutex::default(),
            shells: Mutex::default(),
        }
    }

    fn record(&self, call: String) {
        self.seen.lock().unwrap().push(call);
    }
}

impl Service for ShellRecorder {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    fn host(&self) -> &impl HostService {
        self
    }
}

impl SettingsService for ShellRecorder {}

impl HostService for ShellRecorder {
    fn shell(&self) -> &impl ShellService {
        self
    }
}

impl ShellService for ShellRecorder {
    async fn open(
        &self,
        caller: Caller,
        _: HostShellOpenParams,
    ) -> Result<HostShellOpenResponse, RpcError> {
        let output = caller.open_stream_paced(crate::StreamPacing::Interactive)?;
        let shell = output.id().clone();
        self.shells.lock().unwrap().push(output);
        Ok(HostShellOpenResponse::new(shell))
    }

    fn input(
        &self,
        _: &Caller,
        params: HostShellInputParams,
    ) -> Result<HostShellInputResponse, RpcError> {
        let bytes = params.bytes().unwrap();
        self.record(format!("input {}", String::from_utf8(bytes).unwrap()));
        Ok(HostShellInputResponse {})
    }

    fn resize(
        &self,
        _: &Caller,
        params: HostShellResizeParams,
    ) -> Result<HostShellResizeResponse, RpcError> {
        self.record(format!("resize {}x{}", params.columns, params.rows));
        Ok(HostShellResizeResponse {})
    }

    fn foreground(
        &self,
        _: &Caller,
        _: HostShellForegroundParams,
    ) -> Result<HostShellForegroundResponse, RpcError> {
        self.record("foreground".to_owned());
        Ok(HostShellForegroundResponse::new(Some("vim".to_owned())))
    }
}

// Covers: a shell's input and resizes reach the shell service in the order
// the connection read them; and
// input naming a stream the connection has not open, as another
// connection's shell, which has the same ids, is refused before the
// service hears it, as is a foreground asked of one.
// Owner: protocol server dispatch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shells_input_and_resizes_reach_it_in_the_order_read() {
    let service = Arc::new(ShellRecorder::new());
    let (client, server) = duplex(64 * 1024);
    let serving = Arc::clone(&service);
    let server = tokio::spawn(async move {
        serve_connection(server, &test_info(), serving, std::future::pending()).await
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = MessageReader::new(read);
    let id = |id| Some(RequestId::Number(id));
    send_lines(
        &mut write,
        &[
            hello_line(1, PROTOCOL_VERSION),
            request_with_params(
                2,
                HOST_SHELL_OPEN,
                serde_json::json!({"cwd": "/", "term": "xterm", "columns": 80, "rows": 24}),
            ),
        ],
    )
    .await;
    let opened = [
        next_outcome(&mut reader).await,
        next_outcome(&mut reader).await,
    ];
    // The connection's first stream is the shell's.
    let input = |id, shell: &str, bytes: &[u8]| {
        let params = HostShellInputParams::new(HostStreamId::new(shell), bytes);
        request_with_params(id, HOST_SHELL_INPUT, serde_json::to_value(params).unwrap())
    };
    send_lines(
        &mut write,
        &[
            input(3, "1", b"a"),
            request_with_params(
                4,
                HOST_SHELL_RESIZE,
                serde_json::json!({"shell": "1", "columns": 100, "rows": 30}),
            ),
            input(5, "1", b"b"),
            input(6, "2", b"elsewhere"),
            request_with_params(7, HOST_SHELL_FOREGROUND, serde_json::json!({"shell": "1"})),
            request_with_params(8, HOST_SHELL_FOREGROUND, serde_json::json!({"shell": "2"})),
        ],
    )
    .await;
    let mut outcomes = Vec::new();
    for _ in 0..6 {
        outcomes.push(next_outcome(&mut reader).await);
    }
    write.shutdown().await.unwrap();
    server.await.unwrap().unwrap();

    assert_eq!(opened, [Some((id(1), Ok(()))), Some((id(2), Ok(())))]);
    assert_eq!(
        outcomes,
        [
            Some((id(3), Ok(()))),
            Some((id(4), Ok(()))),
            Some((id(5), Ok(()))),
            Some((id(6), Err(Some(ErrorCode::InvalidParams)))),
            Some((id(7), Ok(()))),
            Some((id(8), Err(Some(ErrorCode::InvalidParams)))),
        ]
    );
    assert_eq!(
        *service.seen.lock().unwrap(),
        ["input a", "resize 100x30", "input b", "foreground"]
    );
}

/// The `host_info` of what `service` answers a hello of `params`, if any.
async fn hello_host_info(
    service: Arc<impl Service + 'static>,
    params: serde_json::Value,
) -> Option<serde_json::Value> {
    let (client, server) = duplex(64 * 1024);
    let server = tokio::spawn(async move {
        serve_connection(server, &test_info(), service, std::future::pending()).await
    });
    let (read, mut write) = tokio::io::split(client);
    send_lines(&mut write, &[request_with_params(1, HELLO, params)]).await;
    write.shutdown().await.unwrap();
    let line = tokio::time::timeout(RESPONSE_DEADLINE, MessageReader::new(read).read_line())
        .await
        .expect("the daemon answers within RESPONSE_DEADLINE")
        .unwrap()
        .expect("an answer to the hello");
    server.await.unwrap().unwrap();
    let Message::Response(Response { outcome, .. }) = Message::parse(&line).unwrap() else {
        panic!("expected a response");
    };
    outcome
        .expect("the hello is accepted")
        .get("host_info")
        .cloned()
}

// Covers: a hello that asks for `host_info` is answered with what
// `rho/host/info` answers, read by the host as that connection's caller,
// only from a person's frontend that declared `answer`, to a daemon that
// serves host calls; any other hello, and one that does not ask, is
// answered without it, and the host never reads the machine for it.
// Owner: protocol server handshake.
#[tokio::test]
async fn a_hello_that_asks_is_answered_with_the_daemons_machine() {
    let hello = |role: &str, capabilities: &[&str], asks: bool| {
        let mut hello = serde_json::json!({
            "protocol": PROTOCOL_VERSION,
            "client": {"name": "test", "version": "0"},
            "role": role,
            "capabilities": capabilities,
        });
        if asks {
            hello["host_info"] = serde_json::Value::Bool(true);
        }
        hello
    };
    let machine = serde_json::to_value(hosting_machine()).unwrap();
    let cases = [
        (
            "a frontend declaring answer that asks",
            hello("frontend", &["answer"], true),
            Some(machine),
            1,
        ),
        (
            "a frontend declaring answer that does not ask",
            hello("frontend", &["answer"], false),
            None,
            0,
        ),
        (
            "a frontend that declared no answer",
            hello("frontend", &[], true),
            None,
            0,
        ),
        ("an agent", hello("agent", &[], true), None, 0),
    ];
    for (case, hello, expected, reads) in cases {
        let service = Arc::new(HostingService::default());
        let answered = hello_host_info(Arc::clone(&service), hello).await;
        assert_eq!(
            (answered, service.callers.lock().unwrap().len()),
            (expected, reads),
            "{case}"
        );
    }
    assert_eq!(
        hello_host_info(
            Arc::new(FakeService::costing(UNUSED)),
            hello("frontend", &["answer"], true),
        )
        .await,
        None,
        "a daemon whose host could not read the machine"
    );
}

/// A daemon whose host never finishes reading the machine, and says when
/// it started.
#[derive(Default)]
struct StuckHost {
    reading: Notify,
}

impl Service for StuckHost {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    fn host(&self) -> &impl HostService {
        self
    }
}

impl SettingsService for StuckHost {}

impl HostService for StuckHost {
    async fn host_info(&self, _: Caller, _: HostInfoParams) -> Result<HostInfo, RpcError> {
        self.reading.notify_one();
        std::future::pending().await
    }
}

// Covers: a daemon that stops while a hello waits for the daemon's machine
// still answers the hello, without it, rather than closing on a hello it
// never answered. Owner: protocol server handshake.
#[tokio::test]
async fn a_daemon_that_stops_while_reading_the_machine_answers_the_hello() {
    let (stop, stopped) = oneshot::channel::<()>();
    let service = Arc::new(StuckHost::default());
    let (client, server) = duplex(64 * 1024);
    let server = tokio::spawn({
        let service = Arc::clone(&service);
        async move {
            let shutdown = async {
                let _ = stopped.await;
            };
            serve_connection(server, &test_info(), service, shutdown).await
        }
    });
    let (read, mut write) = tokio::io::split(client);
    let mut hello = serde_json::json!({
        "protocol": PROTOCOL_VERSION,
        "client": {"name": "test", "version": "0"},
        "role": "frontend",
        "capabilities": ["answer"],
        "host_info": true,
    });
    send_lines(&mut write, &[request_with_params(1, HELLO, hello.take())]).await;
    service.reading.notified().await;
    stop.send(()).unwrap();
    let line = tokio::time::timeout(RESPONSE_DEADLINE, MessageReader::new(read).read_line())
        .await
        .expect("the daemon answers within RESPONSE_DEADLINE")
        .unwrap()
        .expect("an answer to the hello");
    server.await.unwrap().unwrap();
    let Message::Response(Response { outcome, .. }) = Message::parse(&line).unwrap() else {
        panic!("expected a response");
    };
    assert_eq!(
        outcome.expect("the hello is accepted").get("host_info"),
        None
    );
}

// Covers: a Rust client whose handshake asks for the daemon's machine
// keeps what the hello's answer carried, and one that does not ask has
// none. Owner: protocol client handshake.
#[tokio::test]
async fn the_client_keeps_the_machine_its_hello_asked_for() {
    for (options, expected) in [
        (
            crate::HandshakeOptions::default().with_host_info(),
            Some(hosting_machine()),
        ),
        (crate::HandshakeOptions::default(), None),
    ] {
        let (client, server) = duplex(64 * 1024);
        let server = tokio::spawn(async move {
            let service = Arc::new(HostingService::default());
            serve_connection(server, &test_info(), service, std::future::pending()).await
        });
        let hello = crate::ClientHello::frontend(ClientInfo {
            name: "test".into(),
            version: "0".into(),
        });
        let (client, _notifications, _) = Client::handshake_with_options(client, hello, options)
            .await
            .unwrap();
        assert_eq!(client.host_info(), expected.as_ref());
        drop(client);
        server.await.unwrap().unwrap();
    }
}

/// What a daemon whose restart costs `restart` answers the hello of a client
/// that speaks `protocol` and names `build`, and the handshake hooks its
/// service heard.
async fn hello_answer(
    restart: RestartCost,
    protocol: ProtocolVersion,
    build: Option<&BuildId>,
) -> (Result<HelloResponse, VersionMismatch>, Vec<Heard>) {
    let (answer, heard) = hello_answer_declaring(restart, protocol, build, BTreeSet::new()).await;
    let answer = answer.map_err(|refusal| {
        assert_eq!(
            refusal.connection, None,
            "a frontend that declared no answer"
        );
        refusal.mismatch
    });
    (answer, heard)
}

/// What [`hello_answer`] answers a frontend declaring `capabilities`, its
/// refusal whole.
async fn hello_answer_declaring(
    restart: RestartCost,
    protocol: ProtocolVersion,
    build: Option<&BuildId>,
    capabilities: BTreeSet<ClientCapability>,
) -> (Result<HelloResponse, VersionRefusal>, Vec<Heard>) {
    let (client, server) = duplex(64 * 1024);
    let service = Arc::new(FakeService::costing(restart));
    let server = tokio::spawn({
        let service = Arc::clone(&service);
        async move { serve_connection(server, &test_info(), service, std::future::pending()).await }
    });
    let hello = HelloParams {
        protocol,
        client: ClientInfo {
            name: "test".into(),
            version: "0".into(),
        },
        role: ClientRole::Frontend,
        capabilities,
        build: build.cloned(),
    };
    let (read, mut write) = tokio::io::split(client);
    send_lines(
        &mut write,
        &[request_with_params(
            1,
            HELLO,
            serde_json::to_value(hello).unwrap(),
        )],
    )
    .await;
    write.shutdown().await.unwrap();
    let line = tokio::time::timeout(RESPONSE_DEADLINE, MessageReader::new(read).read_line())
        .await
        .expect("the daemon answers within RESPONSE_DEADLINE")
        .unwrap()
        .expect("an answer to the hello");
    server.await.unwrap().unwrap();
    let Message::Response(Response { outcome, .. }) = Message::parse(&line).unwrap() else {
        panic!("expected a response");
    };
    let answer = match outcome {
        Ok(hello) => Ok(serde_json::from_value(hello).unwrap()),
        Err(refusal) => {
            assert_eq!(refusal.error_code(), Some(ErrorCode::VersionMismatch));
            Err(serde_json::from_value(refusal.data.expect("the mismatch")).unwrap())
        }
    };
    let heard = service.heard.lock().unwrap().clone();
    (answer, heard)
}

// Covers: the daemon's version-skew policy at the handshake (#1776). A
// client of its protocol version is accepted. A newer client is refused and
// told that restarting the daemon is the fix and what that would cost; an
// older one is told to change itself, with no cost, since no daemon restart
// helps it. A client of its version that names another build is accepted
// and told what a restart would cost, asked of the service before it hears
// the hello, so that client is not counted; one that names the daemon's
// build, or none, hears nothing of builds. A newer frontend declaring
// `answer` is told it may still restart or update the daemon on that
// connection, and so is an older one, which may put it on another release.
// Owner: protocol server handshake.
#[tokio::test]
async fn hello_tells_a_client_of_another_version_or_build_what_to_change() {
    let newer = ProtocolVersion::new(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor + 1);
    let older = ProtocolVersion::new(0, 0);
    let daemon_build = test_info().build;
    let another_build = BuildId::new("another build");
    let in_use = RestartCost {
        in_progress: 2,
        clients: 1,
    };
    let accepted = |skew| {
        Ok(HelloResponse {
            protocol: PROTOCOL_VERSION,
            daemon: test_info(),
            skew,
        })
    };
    let refusal = |client, fix, restart| VersionMismatch {
        daemon: PROTOCOL_VERSION,
        client,
        fix,
        restart,
    };

    assert_eq!(
        (
            hello_answer(in_use, PROTOCOL_VERSION, Some(&daemon_build)).await,
            hello_answer(in_use, PROTOCOL_VERSION, Some(&another_build)).await,
            hello_answer(in_use, PROTOCOL_VERSION, None).await,
            hello_answer(in_use, newer, Some(&another_build)).await,
            hello_answer(UNUSED, newer, None).await,
            hello_answer(in_use, older, None).await,
            hello_answer_declaring(
                UNUSED,
                newer,
                None,
                BTreeSet::from([ClientCapability::Answer]),
            )
            .await,
            hello_answer_declaring(
                UNUSED,
                older,
                None,
                BTreeSet::from([ClientCapability::Answer]),
            )
            .await,
        ),
        (
            (accepted(None), vec![Heard::Hello]),
            (
                accepted(Some(BuildSkew { restart: in_use })),
                vec![Heard::Skewed, Heard::Hello],
            ),
            (accepted(None), vec![Heard::Hello]),
            (
                Err(refusal(newer, VersionFix::RestartDaemon, Some(in_use))),
                vec![],
            ),
            (
                Err(refusal(newer, VersionFix::RestartDaemon, Some(UNUSED))),
                vec![],
            ),
            (Err(refusal(older, VersionFix::UpdateClient, None)), vec![]),
            (
                Err(VersionRefusal::new(
                    refusal(newer, VersionFix::RestartDaemon, Some(UNUSED)),
                    Some(RefusedConnection::new(false, true)),
                )),
                vec![],
            ),
            (
                Err(VersionRefusal::new(
                    refusal(older, VersionFix::UpdateClient, None),
                    Some(RefusedConnection::new(false, true)),
                )),
                vec![],
            ),
        )
    );
}

// Covers: a handler that panics still answers its request, with an internal
// error, and the connection survives, instead of leaving the client waiting.
// Owner: protocol server dispatch.
#[tokio::test]
async fn a_panicking_handler_answers_with_an_internal_error() {
    let id = |id| Some(RequestId::Number(id));
    let lines = [
        hello_line(1, PROTOCOL_VERSION),
        request_line(2, DAEMON_STATUS),
    ];
    assert_eq!(
        exchange(PanickingService, &lines).await,
        vec![
            (id(1), Ok(())),
            (id(2), Err(Some(ErrorCode::InternalError))),
        ]
    );
}

// Covers: a slow request does not hold up a later one on the same
// connection; at shutdown the connection stops reading but still answers
// every request it already read, including the `rho/daemon/stop` that caused
// the shutdown, and then closes on its own.
// Owner: protocol server dispatch.
// Time is paused, so the status, which only reads, answers before the second
// it has at shutdown.
#[tokio::test(start_paused = true)]
async fn requests_run_concurrently_and_shutdown_answers_those_in_flight() {
    let id = |id| Some(RequestId::Number(id));
    let service = Arc::new(GatedService::default());
    let (client, server) = duplex(64 * 1024);
    let server = tokio::spawn({
        let service = Arc::clone(&service);
        async move {
            let info = test_info();
            let shutdown = Arc::clone(&service).shutdown();
            serve_connection(server, &info, service, shutdown).await
        }
    });
    // The write half stays open, so only the shutdown can close the
    // connection.
    let (read, mut write) = tokio::io::split(client);
    send_lines(
        &mut write,
        &[
            hello_line(1, PROTOCOL_VERSION),
            request_line(2, DAEMON_STATUS),
            request_line(3, DAEMON_STOP),
        ],
    )
    .await;

    let mut reader = MessageReader::new(read);
    assert_eq!(next_outcome(&mut reader).await, Some((id(1), Ok(()))));
    // The stop is answered while the status before it is still waiting.
    assert_eq!(next_outcome(&mut reader).await, Some((id(3), Ok(()))));
    service.release_status.notify_one();
    assert_eq!(next_outcome(&mut reader).await, Some((id(2), Ok(()))));
    assert_eq!(next_outcome(&mut reader).await, None);
    server.await.unwrap().unwrap();
}

fn notice(seq: u64) -> SessionEvent {
    SessionEvent::Notice {
        text: format!("event {seq}"),
    }
}

/// Hosts every session. An attach publishes events 1 to `early` into a
/// subscription of `backlog` events, hands its publisher to the test, and
/// answers. `status` answers once the test releases it. Its connections
/// tell their clients it ends as `ending` says.
struct AttachService {
    backlog: usize,
    early: u64,
    publishers: mpsc::UnboundedSender<Publisher>,
    release_status: Notify,
    ending: Option<DaemonEnding>,
}

impl AttachService {
    fn new(backlog: usize, early: u64) -> (Arc<Self>, mpsc::UnboundedReceiver<Publisher>) {
        Self::ending_as(backlog, early, None)
    }

    fn ending_as(
        backlog: usize,
        early: u64,
        ending: Option<DaemonEnding>,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<Publisher>) {
        let (publishers, receiver) = mpsc::unbounded_channel();
        let service = Self {
            backlog,
            early,
            publishers,
            release_status: Notify::new(),
            ending,
        };
        (Arc::new(service), receiver)
    }
}

impl Service for AttachService {
    nobody_uses_it!();

    fn ending(&self) -> Option<DaemonEnding> {
        self.ending.clone()
    }

    async fn status(&self) -> DaemonStatus {
        self.release_status.notified().await;
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    async fn attach_session(
        &self,
        _: SessionAttachParams,
    ) -> Result<(SessionAttachResponse, Subscription), RpcError> {
        let (publisher, subscription) = subscription(self.backlog, Vec::new());
        for seq in 1..=self.early {
            // A case with `early` over `backlog` lags here on purpose.
            let _ = publisher.try_publish(Seq(seq), notice(seq));
        }
        self.publishers.send(publisher).unwrap();
        let response = SessionAttachResponse {
            stream: StreamId::new("stream"),
            workspace: "/work".into(),
            replay: Replay::Reset,
            replay_events: 0,
            state: JobState::Idle,
            turn: None,
            turn_elapsed_ms: None,
            inputs: Vec::new(),
            title: None,
            options: SessionOptions {
                model: ModelOptions {
                    auth: "api-key".into(),
                    current: ModelRef {
                        provider: "test".into(),
                        model: "model".into(),
                    },
                    available: Vec::new(),
                },
                reasoning: None,
                fast_mode: None,
                permission_mode: PermissionModeOptions {
                    current: PermissionMode::Bypass,
                    available: Vec::new(),
                },
                commands: Vec::new(),
                added_dirs: Vec::new(),
            },
            background: Vec::new(),
        };
        Ok((response, subscription))
    }

    /// Attaches as [`Self::attach_session`] does, and answers with the
    /// query's entry as where it resumed, and its window's budget in the
    /// entry it left out, so a test sees what the route passed on.
    async fn attach_session_query(
        &self,
        query: SessionAttachQuery,
    ) -> Result<(SessionAttachAnswer, Subscription), RpcError> {
        let resumed_after = query.after_entry.clone();
        let earlier = query
            .window
            .map(|window| EntryId::new(format!("before {}", window.max_bytes)));
        let (response, subscription) = self.attach_session(query.params).await?;
        let mut answer = SessionAttachAnswer::new(response);
        answer.resumed_after = resumed_after;
        answer.earlier = earlier;
        Ok((answer, subscription))
    }

    /// Answers as [`Self::attach_session_query`] does for the same session,
    /// entry and window.
    async fn observe_session_query(
        &self,
        query: SessionObserveQuery,
    ) -> Result<(SessionAttachAnswer, Subscription), RpcError> {
        let mut attach = SessionAttachQuery::new(SessionAttachParams {
            session: query.params.session,
            after: query.params.after,
            environment: ClientEnvironment::default(),
            setup: Default::default(),
        });
        attach.after_entry = query.after_entry;
        attach.window = query.window;
        self.attach_session_query(attach).await
    }
}

impl SettingsService for AttachService {}

/// One message the daemon sent, reduced to what the attach tests compare.
#[derive(Debug, PartialEq)]
enum Seen {
    Response(Outcome),
    Event(SessionEventEnvelope),
    Detached(SessionDetachedParams),
    LoginPrompt(AuthLoginPromptParams),
    LoginFinished(AuthLoginFinishedParams),
    ConfigChanged(ConfigChangedParams),
    ModelsChanged(ModelList),
    Stopping(DaemonStoppingParams),
    Frame(BrowserFrameParams),
    Cursor(BrowserCursorParams),
}

fn answered(id: i64) -> Seen {
    Seen::Response((Some(RequestId::Number(id)), Ok(())))
}

fn event(seq: u64) -> Seen {
    Seen::Event(SessionEventEnvelope::new(SessionEventParams {
        session: SessionId::new("s"),
        seq: Seq(seq),
        event: notice(seq),
    }))
}

fn detached(reason: DetachReason) -> Seen {
    Seen::Detached(SessionDetachedParams {
        session: SessionId::new("s"),
        reason,
    })
}

/// A request naming session `s`, with the empty client environment
/// `rho/session/attach` requires; other methods ignore it.
fn session_line(id: i64, method: &str) -> String {
    request_with_params(
        id,
        method,
        serde_json::json!({"session": "s", "environment": {}}),
    )
}

/// The client end of one served connection.
struct Peer {
    reader: MessageReader<ReadHalf<DuplexStream>>,
    writer: WriteHalf<DuplexStream>,
    server: JoinHandle<Result<(), FrameError>>,
}

impl Peer {
    fn connect<Svc: Service + 'static>(service: Arc<Svc>) -> Self {
        Self::connect_until(service, std::future::pending())
    }

    /// A connection the daemon closes once `shutdown` resolves.
    fn connect_until<Svc: Service + 'static>(
        service: Arc<Svc>,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Self {
        let (client, server) = duplex(64 * 1024);
        let server = tokio::spawn(async move {
            let info = test_info();
            serve_connection(server, &info, service, shutdown).await
        });
        let (read, writer) = tokio::io::split(client);
        Self {
            reader: MessageReader::new(read),
            writer,
            server,
        }
    }

    async fn send(&mut self, line: String) {
        send_lines(&mut self.writer, &[line]).await;
    }

    /// The next message, or `None` once the daemon closes.
    async fn read(&mut self) -> Option<Seen> {
        let line = tokio::time::timeout(RESPONSE_DEADLINE, self.reader.read_line())
            .await
            .expect("the daemon sends or closes within RESPONSE_DEADLINE")
            .unwrap()?;
        Some(Self::seen(&line))
    }

    /// As [`Self::read`], however long it takes, for a test whose clock is
    /// paused.
    async fn next_message(&mut self) -> Option<Seen> {
        let line = self.reader.read_line().await.unwrap()?;
        Some(Self::seen(&line))
    }

    fn seen(line: &[u8]) -> Seen {
        match Message::parse(line).unwrap() {
            Message::Response(Response { id, outcome }) => {
                Seen::Response((id, outcome.map(drop).map_err(|error| error.error_code())))
            }
            Message::Notification(jsonrpc::Notification { method, params }) => {
                let params = params.expect("notification params");
                match method.as_str() {
                    SESSION_EVENT => Seen::Event(serde_json::from_value(params).unwrap()),
                    SESSION_DETACHED => Seen::Detached(serde_json::from_value(params).unwrap()),
                    AUTH_LOGIN_PROMPT => Seen::LoginPrompt(serde_json::from_value(params).unwrap()),
                    AUTH_LOGIN_FINISHED => {
                        Seen::LoginFinished(serde_json::from_value(params).unwrap())
                    }
                    CONFIG_CHANGED => Seen::ConfigChanged(serde_json::from_value(params).unwrap()),
                    MODEL_CHANGED => Seen::ModelsChanged(serde_json::from_value(params).unwrap()),
                    DAEMON_STOPPING => Seen::Stopping(serde_json::from_value(params).unwrap()),
                    BROWSER_FRAME => Seen::Frame(serde_json::from_value(params).unwrap()),
                    BROWSER_CURSOR => Seen::Cursor(serde_json::from_value(params).unwrap()),
                    other => panic!("unexpected notification {other}"),
                }
            }
            Message::Request(request) => panic!("unexpected request {request:?}"),
        }
    }

    /// The next `count` messages, failing the test if the daemon closes
    /// first.
    async fn take(&mut self, count: usize) -> Vec<Seen> {
        let mut seen = Vec::new();
        for _ in 0..count {
            seen.push(self.read().await.expect("the daemon sends before closing"));
        }
        seen
    }

    /// Stops sending, as a client that leaves does.
    async fn close_input(&mut self) {
        self.writer.shutdown().await.unwrap();
    }

    /// Every message until the daemon closes; call after [`Self::close_input`].
    async fn remaining(mut self) -> Vec<Seen> {
        let mut seen = Vec::new();
        while let Some(message) = self.read().await {
            seen.push(message);
        }
        self.server.await.unwrap().unwrap();
        seen
    }
}

/// What the test does with the attach's publisher once it has it.
enum Then {
    Publish(u64),
    Drop,
    Close(DetachReason),
}

// Covers: an attach's response precedes every event, even ones published
// before the service answered; events arrive in seq order; a subscription
// that lags, or a publisher that closes with a reason, ends with
// `rho/session/detached` carrying that reason after the queued events.
// Owner: protocol server forwarding.
#[tokio::test]
async fn attach_answers_then_forwards_events_and_the_detach_reason() {
    let cases = [
        (
            "events follow the response in seq order",
            8,
            2,
            Then::Publish(3),
            vec![answered(1), answered(2), event(1), event(2), event(3)],
        ),
        (
            "a full subscription detaches the client as lagged",
            2,
            3,
            Then::Drop,
            vec![
                answered(1),
                answered(2),
                event(1),
                event(2),
                detached(DetachReason::Lagged),
            ],
        ),
        (
            "a closed publisher detaches the client with its reason",
            8,
            1,
            Then::Close(DetachReason::DaemonStopping),
            vec![
                answered(1),
                answered(2),
                event(1),
                detached(DetachReason::DaemonStopping),
            ],
        ),
    ];
    for (name, backlog, early, then, expected) in cases {
        let (service, mut publishers) = AttachService::new(backlog, early);
        let mut peer = Peer::connect(service);
        peer.send(hello_line(1, PROTOCOL_VERSION)).await;
        peer.send(session_line(2, SESSION_ATTACH)).await;
        let publisher = publishers.recv().await.unwrap();
        match then {
            Then::Publish(seq) => assert_eq!(publisher.try_publish(Seq(seq), notice(seq)), Ok(())),
            Then::Drop => drop(publisher),
            Then::Close(reason) => publisher.close(reason),
        }

        assert_eq!(peer.take(expected.len()).await, expected, "{name}");
        peer.close_input().await;
        assert_eq!(peer.remaining().await, Vec::new(), "{name}");
    }
}

// Covers: attaching a session again stops the earlier forwarder, and
// `rho/session/detach` stops the current one, so no event of a replaced or
// detached subscription reaches the client after the response that ended it.
// Owner: protocol server forwarding.
#[tokio::test]
async fn reattach_replaces_and_detach_stops_the_forwarder() {
    let (service, mut publishers) = AttachService::new(8, 0);
    let mut peer = Peer::connect(service);
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(session_line(2, SESSION_ATTACH)).await;
    assert_eq!(peer.take(2).await, vec![answered(1), answered(2)]);
    let replaced = publishers.recv().await.unwrap();
    peer.send(session_line(3, SESSION_ATTACH)).await;
    assert_eq!(peer.take(1).await, vec![answered(3)]);
    let current = publishers.recv().await.unwrap();

    // The replaced forwarder may not have dropped its subscription yet, so
    // this can succeed; it must still never be sent.
    let _ = replaced.try_publish(Seq(1), notice(101));
    assert_eq!(current.try_publish(Seq(1), notice(1)), Ok(()));
    assert_eq!(peer.take(1).await, vec![event(1)]);

    peer.send(session_line(4, SESSION_DETACH)).await;
    assert_eq!(peer.take(1).await, vec![answered(4)]);
    let _ = current.try_publish(Seq(2), notice(2));
    peer.close_input().await;
    assert_eq!(peer.remaining().await, Vec::new());
}

/// When [`timed_card`] happened.
const CARD_AT: u64 = 1_764_158_400_123;

/// The saved entry [`timed_card`] comes after.
fn card_entry() -> EntryId {
    EntryId::new("node-1/3")
}

/// Event 1, timed at [`CARD_AT`], with a failed process's notification,
/// after [`card_entry`].
fn timed_card() -> StreamEvent {
    let mut published = StreamEvent::new(Seq(1), notice(1));
    published.at = Some(CARD_AT);
    published.notification = Some(Box::new(card_notification()));
    published.after_entry = Some(card_entry());
    published
}

fn card_notification() -> NotificationInfo {
    NotificationInfo::new(
        NotificationId::new("card-1"),
        NotificationUrgency::NeedsYou,
        NotificationSubject::Process { id: "p1".into() },
        vec![NotificationItem::new(
            NotificationOutcome::Failed,
            NotificationUrgency::NeedsYou,
            NotificationTone::Error,
            NotificationSubject::Process { id: "p1".into() },
            "exit 1",
        )],
    )
}

// Covers: an event's time, notification and entry reach the client beside
// it, in the one `rho/session/event` notification, so a forwarder that
// dropped any would lose it for every client.
// Owner: protocol server forwarding.
#[tokio::test]
async fn an_events_time_notification_and_entry_ride_beside_it() {
    let (service, mut publishers) = AttachService::new(8, 0);
    let mut peer = Peer::connect(service);
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(session_line(2, SESSION_ATTACH)).await;
    assert_eq!(peer.take(2).await, vec![answered(1), answered(2)]);
    let publisher = publishers.recv().await.unwrap();
    assert_eq!(publisher.try_publish_event(timed_card()), Ok(()));

    let Seen::Event(mut expected) = event(1) else {
        unreachable!("event() is an event")
    };
    expected.at = Some(CARD_AT);
    expected.notification = Some(Box::new(card_notification()));
    expected.after_entry = Some(card_entry());
    assert_eq!(peer.take(1).await, vec![Seen::Event(expected)]);
}

// Covers: an attach or observe query's entry cursor and window reach the
// service, and its answer's resume point and left-out entry reach a
// `Client` that sent the query. A route that decoded the bare params, or
// encoded the bare response, would drop them for every client resuming
// after an unload.
// Owner: protocol server routing.
#[tokio::test]
async fn attach_and_observe_queries_and_their_answers_carry_entry_cursors() {
    let (service, _publishers) = AttachService::new(8, 0);
    let (client, server) = duplex(64 * 1024);
    tokio::spawn(async move {
        serve_connection(server, &test_info(), service, std::future::pending()).await
    });
    let hello = crate::ClientHello::frontend(ClientInfo {
        name: "test".into(),
        version: "0".into(),
    });
    let (client, _notifications, _) = Client::handshake(client, hello).await.unwrap();
    let attach = SessionAttachQuery::new(SessionAttachParams {
        session: SessionId::new("s"),
        after: None,
        environment: ClientEnvironment::default(),
        setup: Default::default(),
    })
    .with_after_entry(card_entry())
    .with_window(ReplayWindow::new(65_536));
    let observe = SessionObserveQuery::new(SessionObserveParams {
        session: SessionId::new("s"),
        after: None,
    })
    .with_after_entry(card_entry())
    .with_window(ReplayWindow::new(65_536));

    let answers = tokio::time::timeout(RESPONSE_DEADLINE, async {
        [
            client.request::<SessionAttachQueried>(&attach).await,
            client.request::<SessionObserveQueried>(&observe).await,
        ]
    })
    .await
    .expect("both answer within RESPONSE_DEADLINE");
    for (name, answer) in ["attach", "observe"].into_iter().zip(answers) {
        let answer = answer.unwrap();
        assert_eq!(
            (answer.resumed_after, answer.earlier),
            (Some(card_entry()), Some(EntryId::new("before 65536"))),
            "{name}"
        );
    }
}

// Covers: a `Client` whose notifications opted into envelopes receives an
// event's time and notification as the server forwards them, and a default
// one still receives the bare `SessionEvent`. A miss leaves Rust clients
// unable to read either, or changes what every existing client receives.
// Runs the real forwarder and client together, so it also fails when the
// server's encoding and the client's decoding disagree, which neither side's
// own tests catch.
// Owner: protocol client notifications.
#[tokio::test]
async fn only_a_client_that_opts_in_receives_an_events_time_and_notification() {
    let params = SessionEventParams {
        session: SessionId::new("s"),
        seq: Seq(1),
        event: notice(1),
    };
    let mut envelope = SessionEventEnvelope::new(params.clone());
    envelope.at = Some(CARD_AT);
    envelope.notification = Some(Box::new(card_notification()));
    envelope.after_entry = Some(card_entry());
    /// How a case sets up a client's notifications.
    type Setup = fn(Notifications) -> Notifications;
    let cases: [(&str, Setup, DaemonNotification); 2] = [
        (
            "default",
            |notifications| notifications,
            DaemonNotification::SessionEvent(params),
        ),
        (
            "opted in",
            Notifications::with_session_event_envelopes,
            DaemonNotification::SessionEventEnvelope(envelope),
        ),
    ];
    for (name, opt, expected) in cases {
        let (service, mut publishers) = AttachService::new(8, 0);
        let (client, server) = duplex(64 * 1024);
        tokio::spawn(async move {
            serve_connection(server, &test_info(), service, std::future::pending()).await
        });
        let hello = crate::ClientHello::frontend(ClientInfo {
            name: "test".into(),
            version: "0".into(),
        });
        let (client, notifications, _) = Client::handshake(client, hello).await.unwrap();
        let mut notifications = opt(notifications);
        let attach = SessionAttachParams {
            session: SessionId::new("s"),
            after: None,
            environment: ClientEnvironment::default(),
            setup: Default::default(),
        };
        tokio::time::timeout(RESPONSE_DEADLINE, client.request::<SessionAttach>(&attach))
            .await
            .expect("the attach answers within RESPONSE_DEADLINE")
            .unwrap();
        let publisher = publishers.recv().await.unwrap();
        assert_eq!(publisher.try_publish_event(timed_card()), Ok(()));

        let received = tokio::time::timeout(RESPONSE_DEADLINE, notifications.recv())
            .await
            .expect("the event arrives within RESPONSE_DEADLINE");
        assert_eq!(received, Some(expected), "{name}");
    }
}

// Covers: when the client leaves, the connection drops its subscriptions at
// once (the publisher sees it gone) while a call already read still answers,
// and a live subscription does not keep the connection open.
// Owner: protocol server forwarding.
#[tokio::test]
async fn leaving_stops_forwarders_while_calls_in_flight_still_answer() {
    let (service, mut publishers) = AttachService::new(8, 0);
    let mut peer = Peer::connect(Arc::clone(&service));
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(session_line(2, SESSION_ATTACH)).await;
    assert_eq!(peer.take(2).await, vec![answered(1), answered(2)]);
    let publisher = publishers.recv().await.unwrap();

    peer.send(request_line(3, DAEMON_STATUS)).await;
    peer.close_input().await;
    tokio::time::timeout(RESPONSE_DEADLINE, publisher.closed())
        .await
        .expect("the connection drops the subscription within RESPONSE_DEADLINE");
    assert_eq!(
        publisher.try_publish(Seq(1), notice(1)),
        Err(Published::Gone)
    );
    service.release_status.notify_one();
    assert_eq!(peer.remaining().await, vec![answered(3)]);
}

// Covers: as the connection ends, a forwarder still sends what its publisher
// already published and the reason of a publisher already closed, so a
// service that closes its publishers before ending connections tells each
// client why it was detached.
// Owner: protocol server forwarding.
#[tokio::test]
async fn ending_sends_what_was_published_and_why_the_publisher_closed() {
    let (service, mut publishers) = AttachService::new(8, 0);
    let mut peer = Peer::connect(service);
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(session_line(2, SESSION_ATTACH)).await;
    assert_eq!(peer.take(2).await, vec![answered(1), answered(2)]);
    let publisher = publishers.recv().await.unwrap();

    assert_eq!(publisher.try_publish(Seq(1), notice(1)), Ok(()));
    publisher.close(DetachReason::DaemonStopping);
    peer.close_input().await;
    assert_eq!(
        peer.remaining().await,
        vec![event(1), detached(DetachReason::DaemonStopping)]
    );
}

// Covers: a connection the daemon's shutdown closes tells a client whose
// hello it accepted how the daemon ends (#1995), as its last notification,
// after each session's detach reason, so a client that follows no session
// can tell a restart from a stop; one still awaiting its hello hears
// nothing, as it may speak another protocol.
// Owner: protocol server shutdown.
#[tokio::test]
async fn shutdown_tells_each_accepted_client_how_the_daemon_ends() {
    let upgrade = DaemonEnding::upgrade("9.9.9");
    let (service, mut publishers) = AttachService::ending_as(8, 0, Some(upgrade.clone()));
    let (stop, stopped) = oneshot::channel::<()>();
    let (stop_waiting, waiting_stopped) = oneshot::channel::<()>();
    let mut accepted = Peer::connect_until(Arc::clone(&service), async {
        let _ = stopped.await;
    });
    let waiting = Peer::connect_until(service, async {
        let _ = waiting_stopped.await;
    });
    accepted.send(hello_line(1, PROTOCOL_VERSION)).await;
    accepted.send(session_line(2, SESSION_ATTACH)).await;
    assert_eq!(accepted.take(2).await, vec![answered(1), answered(2)]);
    // As the daemon detaches every client before it closes connections.
    publishers
        .recv()
        .await
        .unwrap()
        .close(DetachReason::Restarting);

    stop.send(()).unwrap();
    stop_waiting.send(()).unwrap();

    assert_eq!(
        (accepted.remaining().await, waiting.remaining().await),
        (
            vec![
                detached(DetachReason::Restarting),
                Seen::Stopping(DaemonStoppingParams::new(upgrade)),
            ],
            vec![],
        )
    );
}

// Covers: a closing connection whose peer stopped reading, with its socket
// and notification queue full, ends with `Stalled` once a write has waited
// CLOSE_GRACE, instead of holding the daemon's stop open forever.
// Owner: protocol server forwarding.
#[tokio::test(start_paused = true)]
async fn a_peer_that_stops_reading_cannot_hold_a_closing_connection_open() {
    let events = 4 * crate::forward::NOTIFICATION_QUEUE as u64;
    let (service, mut publishers) = AttachService::new(events as usize, 0);
    let (client, server) = duplex(1024);
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let info = test_info();
        let shutdown = async {
            let _ = stopped.await;
        };
        serve_connection(server, &info, service, shutdown).await
    });
    // The read half stays open and unread, as a suspended client's does.
    let (_unread, mut writer) = tokio::io::split(client);
    send_lines(
        &mut writer,
        &[
            hello_line(1, PROTOCOL_VERSION),
            session_line(2, SESSION_ATTACH),
        ],
    )
    .await;
    let publisher = publishers.recv().await.unwrap();
    for seq in 1..=events {
        assert_eq!(publisher.try_publish(Seq(seq), notice(seq)), Ok(()));
    }
    publisher.close(DetachReason::DaemonStopping);

    stop.send(()).unwrap();
    let ended = tokio::time::timeout(RESPONSE_DEADLINE, server)
        .await
        .expect("the closing connection ends within RESPONSE_DEADLINE")
        .unwrap();
    assert!(
        matches!(ended, Err(FrameError::Stalled { grace }) if grace == CLOSE_GRACE),
        "{ended:?}"
    );
}

/// Starts each login with a relay that has already sent its prompt and, with
/// `finish_early`, its end, before the service answers; hands the relay of
/// a login it did not finish to the test.
struct LoginService {
    finish_early: bool,
    relays: mpsc::UnboundedSender<LoginRelay>,
}

fn login_prompt() -> LoginPrompt {
    LoginPrompt {
        url: "https://example.test/device".into(),
        user_code: Some("CODE".into()),
        url_with_code: None,
        instruction: "Enter the code.".into(),
    }
}

impl Service for LoginService {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    async fn login(
        &self,
        _: AuthLoginParams,
    ) -> Result<(AuthLoginResponse, LoginStream), RpcError> {
        let (relay, stream) = login_relay();
        relay.prompt(login_prompt());
        if self.finish_early {
            relay.succeed(vec![refreshed_list()]);
        } else {
            self.relays.send(relay).unwrap();
        }
        let response = AuthLoginResponse {
            login: LoginId::new("l1"),
        };
        Ok((response, stream))
    }
}

impl SettingsService for LoginService {}

/// The model list a test login's daemon fetched once it saved.
fn refreshed_list() -> ModelListRefresh {
    ModelListRefresh {
        provider: "xai".into(),
        list: ModelListKind::Chat,
        outcome: ModelRefreshOutcome::Refreshed { models: 3 },
    }
}

fn login_line(id: i64) -> String {
    request_with_params(
        id,
        AUTH_LOGIN,
        serde_json::json!({"auth": "xai-oauth", "environment": {}}),
    )
}

// Covers: a login's response precedes its prompt and end even when the
// login sent both before the service answered, and the end is the login's
// last message (#1662).
// Owner: protocol server forwarding.
#[tokio::test]
async fn a_login_answers_then_forwards_its_prompt_and_end() {
    let (relays, _) = mpsc::unbounded_channel();
    let service = Arc::new(LoginService {
        finish_early: true,
        relays,
    });
    let mut peer = Peer::connect(service);
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(login_line(2)).await;

    assert_eq!(
        peer.take(4).await,
        vec![
            answered(1),
            answered(2),
            Seen::LoginPrompt(AuthLoginPromptParams {
                login: LoginId::new("l1"),
                prompt: login_prompt(),
            }),
            Seen::LoginFinished(AuthLoginFinishedParams {
                login: LoginId::new("l1"),
                outcome: LoginOutcome::Succeeded,
                refreshed: vec![refreshed_list()],
            }),
        ]
    );
    peer.close_input().await;
    assert_eq!(peer.remaining().await, Vec::new());
}

// Covers: when the client that started a login leaves, the connection
// drops the login's stream, so the login sees its client gone and the
// daemon can cancel it (#1662).
// Owner: protocol server forwarding.
#[tokio::test]
async fn leaving_tells_a_login_its_client_is_gone() {
    let (relays, mut started) = mpsc::unbounded_channel();
    let service = Arc::new(LoginService {
        finish_early: false,
        relays,
    });
    let mut peer = Peer::connect(service);
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(login_line(2)).await;
    let relay = started.recv().await.unwrap();
    assert_eq!(
        peer.take(3).await,
        vec![
            answered(1),
            answered(2),
            Seen::LoginPrompt(AuthLoginPromptParams {
                login: LoginId::new("l1"),
                prompt: login_prompt(),
            }),
        ]
    );

    peer.close_input().await;
    tokio::time::timeout(RESPONSE_DEADLINE, relay.closed())
        .await
        .expect("the connection drops the login's stream within RESPONSE_DEADLINE");
    assert_eq!(peer.remaining().await, Vec::new());
}

/// Starts each browser watch with a relay that has already sent its first
/// frame before the service answers, and hands the relay to the test.
/// Records the text of each `text` input as it starts; one whose text is
/// `held` waits for the test to add a permit to `gate`.
struct BrowserService {
    senders: mpsc::UnboundedSender<BrowserFrameSender>,
    started: Mutex<Vec<String>>,
    gate: tokio::sync::Semaphore,
}

impl BrowserService {
    fn new(senders: mpsc::UnboundedSender<BrowserFrameSender>) -> Self {
        Self {
            senders,
            started: Mutex::default(),
            gate: tokio::sync::Semaphore::new(0),
        }
    }

    fn started(&self) -> Vec<String> {
        self.started.lock().unwrap().clone()
    }
}

impl Service for BrowserService {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    async fn watch_browser(
        &self,
        _: BrowserWatchParams,
    ) -> Result<(BrowserWatchResponse, BrowserFrames), RpcError> {
        let (sender, frames) = browser_frames();
        sender.send(frame(1)).unwrap();
        self.senders.send(sender).unwrap();
        let response =
            BrowserWatchResponse::new(BrowserWatchId::new("w1"), BrowserViewport::new(1280, 800));
        Ok((response, frames))
    }

    async fn browser_input(
        &self,
        params: BrowserInputParams,
    ) -> Result<BrowserInputResponse, RpcError> {
        let BrowserInput::Text { text } = params.input else {
            panic!("the tests send text");
        };
        self.started.lock().unwrap().push(text.clone());
        if text == "held" {
            self.gate.acquire().await.unwrap().forget();
        }
        Ok(BrowserInputResponse::default())
    }
}

impl SettingsService for BrowserService {}

/// Frame `seq` of watch `w1`.
fn frame(seq: u64) -> BrowserFrameParams {
    BrowserFrameParams::new(
        BrowserWatchId::new("w1"),
        seq,
        "image/jpeg",
        "aGk=",
        640,
        400,
        1_792_133_984_000 + seq,
    )
}

fn custom_act_params() -> serde_json::Value {
    serde_json::json!({
        "pull_request": {"host": "git.example.com", "owner": "team", "name": "app", "number": 12},
        "action": {"kind": "custom", "id": "merge_without_approvals"},
    })
}

fn watch_params() -> serde_json::Value {
    serde_json::json!({"session": "s", "tab": "tab-1", "max_width": 640, "max_height": 400})
}

/// Connects to a [`BrowserService`] and starts a watch, returning its relay
/// once the watch's response and first frame arrived.
async fn watching() -> (Peer, BrowserFrameSender) {
    let (senders, mut started) = mpsc::unbounded_channel();
    let mut peer = Peer::connect(Arc::new(BrowserService::new(senders)));
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(request_with_params(2, BROWSER_WATCH, watch_params()))
        .await;
    let sender = started.recv().await.unwrap();
    assert_eq!(
        peer.take(3).await,
        vec![answered(1), answered(2), Seen::Frame(frame(1))]
    );
    (peer, sender)
}

// Covers: a browser watch's response precedes the frame its relay sent
// before the service answered, later frames and cursors follow, and the
// forwarding ends with the relay, sending nothing after.
// Owner: protocol server forwarding.
#[tokio::test]
async fn a_browser_watch_answers_then_forwards_its_frames() {
    let (mut peer, sender) = watching().await;
    let pointer = BrowserCursorParams::new(BrowserWatchId::new("w1"), BrowserCursor::Pointer);

    sender.send(frame(2)).unwrap();
    assert_eq!(peer.take(1).await, vec![Seen::Frame(frame(2))]);
    sender.send_cursor(pointer.clone());
    assert_eq!(peer.take(1).await, vec![Seen::Cursor(pointer)]);
    drop(sender);
    peer.close_input().await;
    assert_eq!(peer.remaining().await, Vec::new());
}

// Covers: when the client that started a browser watch leaves, the
// connection drops the watch's frames, so the daemon sees nobody watches
// and can stop the screencast.
// Owner: protocol server forwarding.
#[tokio::test]
async fn leaving_tells_a_browser_watch_its_client_is_gone() {
    let (mut peer, sender) = watching().await;

    peer.close_input().await;
    tokio::time::timeout(RESPONSE_DEADLINE, sender.closed())
        .await
        .expect("the connection drops the watch's frames within RESPONSE_DEADLINE");
    assert_eq!(peer.remaining().await, Vec::new());
}

fn text_input(id: i64, text: &str) -> String {
    request_with_params(
        id,
        BROWSER_INPUT,
        serde_json::json!({"session": "s", "tab": "tab-1", "input": {"type": "text", "text": text}}),
    )
}

// Covers: a connection runs a person's browser input in the order it sent
// it, each after the one before has answered, so a pipelining client's
// keys never land out of order, while its other calls are answered
// meanwhile.
// Owner: protocol server routing.
#[tokio::test]
async fn pipelined_browser_input_runs_in_order() {
    let (senders, _) = mpsc::unbounded_channel();
    let service = Arc::new(BrowserService::new(senders));
    let mut peer = Peer::connect(Arc::clone(&service));
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(text_input(2, "held")).await;
    peer.send(text_input(3, "next")).await;
    peer.send(request_line(4, DAEMON_STATUS)).await;

    let before = peer.take(2).await;
    let started_before = service.started();
    service.gate.add_permits(1);
    let after = peer.take(2).await;

    assert_eq!(
        (before, started_before, after, service.started()),
        (
            vec![answered(1), answered(4)],
            vec!["held".to_owned()],
            vec![answered(2), answered(3)],
            vec!["held".to_owned(), "next".to_owned()],
        )
    );
    peer.close_input().await;
    assert_eq!(peer.remaining().await, Vec::new());
}

/// Serves one settings namespace whose state the test publishes.
struct ConfigService {
    state: tokio::sync::watch::Sender<Arc<ConfigGetResponse>>,
}

impl Service for ConfigService {
    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();
    nobody_uses_it!();
}

impl SettingsService for ConfigService {
    async fn get_config(&self, _: ConfigGetParams) -> Result<ConfigWatch, RpcError> {
        Ok(ConfigWatch::new(self.state.subscribe()))
    }
}

/// A state whose `entries` are bool settings, at `revision`.
fn config_state(revision: &str, entries: &[(&str, bool)]) -> Arc<ConfigGetResponse> {
    Arc::new(ConfigGetResponse {
        revision: ConfigRevision::new(revision),
        values: entries
            .iter()
            .map(|(key, value)| (SettingKey::new(*key), global(*value)))
            .collect(),
        errors: Vec::new(),
    })
}

fn global(value: bool) -> SettingEntry {
    SettingEntry {
        value: Some(SettingValue::Bool(value)),
        source: ValueSource::Global,
    }
}

fn config_get_line(id: i64) -> String {
    request_with_params(
        id,
        CONFIG_GET,
        serde_json::json!({"namespace": {"kind": "agent"}}),
    )
}

// Covers: `rho/config/get` answers, then sends `rho/config/changed` with
// every entry that changed since the last notification, even when two
// states were published before the forwarder ran, and with none when only
// the revision moved; reading the namespace again replaces the forwarder
// instead of adding a second one.
// Owner: protocol server config forwarding.
#[tokio::test]
async fn config_get_answers_then_forwards_every_changed_entry() {
    let service = Arc::new(ConfigService {
        state: tokio::sync::watch::Sender::new(config_state("r0", &[("a", false), ("b", false)])),
    });
    let mut peer = Peer::connect(Arc::clone(&service));
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(config_get_line(2)).await;
    assert_eq!(peer.take(2).await, [answered(1), answered(2)]);

    // Two writes before the forwarder wakes: it sees only the second state,
    // and must still report `a`.
    service
        .state
        .send_replace(config_state("r1", &[("a", true), ("b", false)]));
    service
        .state
        .send_replace(config_state("r2", &[("a", true), ("b", true)]));
    let changed = |revision: &str, entries: &[(&str, bool)]| {
        Seen::ConfigChanged(ConfigChangedParams {
            namespace: ConfigNamespace::Agent,
            revision: ConfigRevision::new(revision),
            values: entries
                .iter()
                .map(|(key, value)| (SettingKey::new(*key), global(*value)))
                .collect(),
            errors: Vec::new(),
        })
    };
    assert_eq!(
        peer.take(1).await,
        [changed("r2", &[("a", true), ("b", true)])]
    );

    peer.send(config_get_line(3)).await;
    assert_eq!(peer.take(1).await, [answered(3)]);
    service
        .state
        .send_replace(config_state("r3", &[("a", false), ("b", true)]));
    assert_eq!(peer.take(1).await, [changed("r3", &[("a", false)])]);
    service
        .state
        .send_replace(config_state("r4", &[("a", false), ("b", true)]));
    assert_eq!(peer.take(1).await, [changed("r4", &[])]);
    peer.close_input().await;
    assert_eq!(peer.remaining().await, []);
}

/// Serves the model list, which the test publishes.
struct ModelService {
    list: tokio::sync::watch::Sender<Arc<ModelList>>,
}

impl Service for ModelService {
    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();
    nobody_uses_it!();
}

impl SettingsService for ModelService {
    async fn list_models(&self, _: ModelListParams) -> Result<ModelWatch, RpcError> {
        Ok(ModelWatch::new(self.list.subscribe()))
    }
}

/// A list of `models`, each `provider/model`.
fn model_list(models: &[&str]) -> ModelList {
    ModelList {
        models: models
            .iter()
            .map(|reference| {
                let (provider, model) = reference.split_once('/').unwrap();
                ModelChoice {
                    model: ModelRef {
                        provider: provider.into(),
                        model: model.into(),
                    },
                    label: model.into(),
                    reasoning: None,
                }
            })
            .collect(),
        claude_cli: Vec::new(),
    }
}

// Covers: `rho/model/list` answers, then sends `rho/model/changed` with the
// whole list each time it changes; listing again replaces the forwarder
// instead of adding a second one.
// Owner: protocol server model forwarding.
#[tokio::test]
async fn model_list_answers_then_forwards_each_changed_list() {
    let service = Arc::new(ModelService {
        list: tokio::sync::watch::Sender::new(Arc::new(model_list(&["openai/gpt-5.5"]))),
    });
    let mut peer = Peer::connect(Arc::clone(&service));
    let list_line =
        |id| request_with_params(id, MODEL_LIST, serde_json::json!({"environment": {}}));
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.send(list_line(2)).await;
    assert_eq!(peer.take(2).await, [answered(1), answered(2)]);

    let grown = model_list(&["openai/gpt-5.5", "xai/grok-5"]);
    service.list.send_replace(Arc::new(grown.clone()));
    assert_eq!(peer.take(1).await, [Seen::ModelsChanged(grown)]);

    peer.send(list_line(3)).await;
    assert_eq!(peer.take(1).await, [answered(3)]);
    let shrunk = model_list(&["xai/grok-5"]);
    service.list.send_replace(Arc::new(shrunk.clone()));
    assert_eq!(peer.take(1).await, [Seen::ModelsChanged(shrunk)]);
    peer.close_input().await;
    assert_eq!(peer.remaining().await, []);
}

/// Serves the job list, which the test publishes.
struct JobService {
    jobs: tokio::sync::watch::Sender<Arc<crate::BuiltJobs>>,
}

impl Service for JobService {
    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    async fn restart(&self) {}

    async fn list_jobs(&self) -> JobListResponse {
        self.jobs.borrow().list.clone()
    }

    async fn watch_jobs(&self) -> Option<JobWatch> {
        Some(JobWatch::built(self.jobs.subscribe()))
    }

    fn host(&self) -> &impl HostService {
        self
    }

    nobody_uses_it!();
}

impl SettingsService for JobService {}

impl HostService for JobService {
    fn linked(&self) -> &impl crate::LinkedService {
        self
    }
}

impl crate::LinkedService for JobService {
    fn shows_in(&self, folder: &std::path::Path) -> bool {
        folder == std::path::Path::new("/work")
    }
}

#[path = "linked_jobs_tests.rs"]
mod linked_jobs;

fn job(id: &str, state: JobState) -> JobSummary {
    JobSummary {
        id: JobId::new(id),
        kind: JobKind::Subagent,
        state,
        workspace: "/work".into(),
        parent: None,
        parent_address: None,
        started_by_machine: None,
        grant: None,
        grant_limit: None,
        session: None,
        run: None,
        workflow_run: None,
        result_pending: false,
        created_at: 0,
        updated_at: 0,
        error: None,
        queue: None,
        live: None,
        worktree: None,
        worktree_stale: false,
        child: None,
        seen: Default::default(),
        prompted_by: None,
        waiting: None,
        agent: None,
        engine: None,
        title: None,
        bot_channel: None,
    }
}

/// `jobs`, as a list built `after` some moment.
fn built_jobs(after: Duration, jobs: Vec<JobSummary>) -> Arc<crate::BuiltJobs> {
    let at = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000) + after;
    Arc::new(crate::BuiltJobs::new(JobListResponse { jobs }, at))
}

/// A client on a connection of its own to `service`.
async fn job_client(service: &Arc<JobService>) -> (Client, crate::Notifications) {
    let (client, server) = duplex(64 * 1024);
    let service = Arc::clone(service);
    tokio::spawn(async move {
        serve_connection(server, &test_info(), service, std::future::pending()).await
    });
    let hello = crate::ClientHello::frontend(ClientInfo {
        name: "test".into(),
        version: "0".into(),
    });
    let (client, notifications, _) = Client::handshake(client, hello).await.unwrap();
    (client, notifications)
}

async fn listed_jobs(client: &Client, query: JobListQuery) -> Vec<JobSummary> {
    tokio::time::timeout(RESPONSE_DEADLINE, client.request::<JobListQueried>(&query))
        .await
        .expect("the list answers within RESPONSE_DEADLINE")
        .unwrap()
        .jobs
}

/// The jobs of the next notification, which removes none.
async fn next_job_change(notifications: &mut crate::Notifications) -> Vec<JobSummary> {
    let received = tokio::time::timeout(RESPONSE_DEADLINE, notifications.recv())
        .await
        .expect("the change arrives within RESPONSE_DEADLINE");
    let Some(DaemonNotification::JobChanged(changed)) = received else {
        panic!("expected a job change, got {received:?}");
    };
    assert_eq!(changed.removed, []);
    changed.jobs
}

// Covers: a followed `rho/job/list` answers without finished jobs by
// default, then sends `rho/job/changed` with the jobs that changed, a
// followed job that finished included, as the client decodes it; a list
// read once still answers every job.
// Owner: protocol server job forwarding.
#[tokio::test]
async fn followed_job_list_answers_then_forwards_changed_jobs() {
    let running = job("a", JobState::Running);
    let done = job("b", JobState::Completed);
    let service = Arc::new(JobService {
        jobs: tokio::sync::watch::Sender::new(built_jobs(
            Duration::ZERO,
            vec![running.clone(), done.clone()],
        )),
    });
    let (client, mut notifications) = job_client(&service).await;
    let request = |query| listed_jobs(&client, query);
    let follow = JobListQuery {
        follow: true,
        ..JobListQuery::default()
    };
    assert_eq!(request(follow).await, vec![running.clone()]);
    assert_eq!(
        request(JobListQuery::default()).await,
        [running.clone(), done.clone()]
    );

    let finished = job("a", JobState::Completed);
    let started = job("c", JobState::Running);
    service.jobs.send_replace(built_jobs(
        Duration::ZERO,
        vec![finished.clone(), done, started.clone()],
    ));
    assert_eq!(
        next_job_change(&mut notifications).await,
        [finished, started]
    );
}

// Covers: of two connections that follow the same list, the one that
// counts the turns' time itself gets no job of which only that time passed,
// and the job whole once something else of it changes, while the one that
// does not ask for it gets both, as before the field.
// Owner: protocol server job forwarding.
#[tokio::test]
async fn only_a_client_that_counts_the_turns_time_is_spared_it() {
    let running = |elapsed, title: Option<&str>| JobSummary {
        live: Some(crate::JobLive {
            title: title.map(str::to_owned),
            model: ModelRef {
                provider: "xai".into(),
                model: "grok-fixture".into(),
            },
            turn_elapsed_ms: Some(elapsed),
            usage: None,
            activity: None,
            inputs: Vec::new(),
        }),
        ..job("a", JobState::Running)
    };
    let service = Arc::new(JobService {
        jobs: tokio::sync::watch::Sender::new(built_jobs(
            Duration::ZERO,
            vec![running(5_000, None)],
        )),
    });
    let (counting, mut counted) = job_client(&service).await;
    let (plain, mut every) = job_client(&service).await;
    let follow = JobListQuery::following(FinishedJobs::Omit);
    listed_jobs(&counting, follow.clone().counting_turn_time()).await;
    listed_jobs(&plain, follow).await;

    let ran = running(5_500, None);
    service
        .jobs
        .send_replace(built_jobs(Duration::from_millis(500), vec![ran.clone()]));
    assert_eq!(next_job_change(&mut every).await, [ran]);
    let titled = running(6_000, Some("Bench the parser"));
    service
        .jobs
        .send_replace(built_jobs(Duration::from_secs(1), vec![titled.clone()]));
    assert_eq!(
        next_job_change(&mut every).await,
        std::slice::from_ref(&titled)
    );
    assert_eq!(next_job_change(&mut counted).await, [titled]);
}

/// Records which connection took a session's browser over, and which
/// connections left.
#[derive(Default)]
struct ControlService {
    heard: Mutex<Vec<(&'static str, crate::ConnectionId)>>,
}

impl Service for ControlService {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    async fn control_browser_from(
        &self,
        connection: crate::ConnectionId,
        _: crate::methods::BrowserControlParams,
    ) -> Result<crate::methods::BrowserControlResponse, RpcError> {
        self.heard.lock().unwrap().push(("control", connection));
        Ok(crate::methods::BrowserControlResponse::default())
    }

    fn left_connection(&self, connection: crate::ConnectionId) {
        self.heard.lock().unwrap().push(("left", connection));
    }
}

impl SettingsService for ControlService {}

/// Counts the connections that left, overriding only [`Service::left`].
#[derive(Default)]
struct LeftService {
    left: Mutex<usize>,
}

impl Service for LeftService {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    fn left(&self) {
        *self.left.lock().unwrap() += 1;
    }
}

impl SettingsService for LeftService {}

fn take_over(id: i64) -> String {
    request_with_params(
        id,
        BROWSER_CONTROL,
        serde_json::json!({"session": "s", "driver": "user"}),
    )
}

// Covers: a person's browser control reaches the service with the
// connection that sent it, and that connection's leaving names the same
// connection, each connection its own; a service that overrides only
// `left` still hears every connection leave. Otherwise a browser a person
// took over stays theirs after their client is gone, and the agent waits
// on it for good.
// Owner: protocol server connection identity.
#[tokio::test]
async fn a_connection_that_took_a_browser_over_is_named_when_it_leaves() {
    let service = Arc::new(ControlService::default());
    let mut first = Peer::connect(Arc::clone(&service));
    let mut second = Peer::connect(Arc::clone(&service));
    for peer in [&mut first, &mut second] {
        peer.send(hello_line(1, PROTOCOL_VERSION)).await;
        peer.send(take_over(2)).await;
        peer.take(2).await;
    }
    first.close_input().await;
    first.remaining().await;
    second.close_input().await;
    second.remaining().await;
    let counting = Arc::new(LeftService::default());
    let mut counted = Peer::connect(Arc::clone(&counting));
    counted.send(hello_line(1, PROTOCOL_VERSION)).await;
    counted.take(1).await;
    counted.close_input().await;
    counted.remaining().await;

    let heard = service.heard.lock().unwrap().clone();
    let [("control", a), ("control", b), ("left", left_a), ("left", left_b)] = heard[..] else {
        panic!("heard {heard:?}");
    };
    assert_eq!(
        (a != b, left_a, left_b, *counting.left.lock().unwrap()),
        (true, a, b, 1)
    );
}

/// Holds each browser takeover until `release` is notified, then records
/// it; records each connection that left.
#[derive(Default)]
struct HeldControlService {
    release: Notify,
    heard: Mutex<Vec<&'static str>>,
}

impl Service for HeldControlService {
    nobody_uses_it!();

    async fn status(&self) -> DaemonStatus {
        test_status()
    }

    async fn stop(&self) {}

    hosts_no_sessions!();

    async fn control_browser_from(
        &self,
        _: crate::ConnectionId,
        _: crate::methods::BrowserControlParams,
    ) -> Result<crate::methods::BrowserControlResponse, RpcError> {
        self.release.notified().await;
        self.heard.lock().unwrap().push("control");
        Ok(crate::methods::BrowserControlResponse::default())
    }

    fn left_connection(&self, _: crate::ConnectionId) {
        self.heard.lock().unwrap().push("left");
    }
}

impl SettingsService for HeldControlService {}

// Covers: a browser takeover a client sent just before it closed reaches
// the service before the client's leaving does, even when the takeover is
// still running as the connection stops reading. Otherwise the daemon
// hands the browser to a connection that already left, and nothing ever
// gives it back to the agent.
// Owner: protocol server connection identity.
#[tokio::test(start_paused = true)]
async fn a_takeover_sent_before_closing_is_heard_before_the_leaving() {
    let service = Arc::new(HeldControlService::default());
    let mut peer = Peer::connect(Arc::clone(&service));
    peer.send(hello_line(1, PROTOCOL_VERSION)).await;
    peer.take(1).await;
    peer.send(take_over(2)).await;
    peer.close_input().await;
    // Paused time moves only once every task waits: the reader has seen
    // the input end, and the takeover waits on its release.
    // timing-ok: paused clock; elapses only once the reader and the takeover both wait.
    tokio::time::sleep(Duration::from_secs(1)).await;
    service.release.notify_one();
    peer.remaining().await;

    assert_eq!(*service.heard.lock().unwrap(), ["control", "left"]);
}
