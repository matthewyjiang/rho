//! A daemon that listens on the network itself, through the real binary:
//! what a device reaching it over a WebSocket can make it believe, an
//! address that cannot be listened on yet, and a restart keeping the port.

use futures_util::{SinkExt, StreamExt};
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{StatusAnswered, DAEMON_STOPPING},
    NetworkAddress, StatusParams, PROTOCOL_VERSION,
};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    tungstenite::{
        client::IntoClientRequest, http::HeaderValue, protocol::frame::coding::CloseCode,
        Message as WsMessage,
    },
    MaybeTlsStream, WebSocketStream,
};

use super::{
    serve_http::{status_without_token, HeldAddress},
    sessions::{Sandbox, DEADLINE},
};

/// Has `sandbox`'s next daemon listen on `addresses`, each
/// `(address, serves)`. One runs first to make its private folder, which it
/// would refuse from a test.
pub(super) async fn listen_on(sandbox: &Sandbox, addresses: &[(&str, &str)]) {
    listen_as(sandbox, json!({}), addresses).await;
}

/// [`listen_on`], with the MCP server set to `mcp`.
pub(super) async fn listen_as(sandbox: &Sandbox, mcp: Value, addresses: &[(&str, &str)]) {
    let addresses: Vec<Value> = addresses
        .iter()
        .map(|(address, serves)| json!({"address": address, "serves": serves}))
        .collect();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    drop(client);
    let stopped = tokio::process::Command::from(sandbox.rho("fixed"))
        .args(["daemon", "stop"])
        .status()
        .await
        .unwrap();
    assert!(stopped.success(), "rho daemon stop");
    daemon.wait().unwrap();
    std::fs::write(
        sandbox.isolated.rho_home().join("daemon/network.json"),
        // The store the sandbox's daemons read, as pairing would record it:
        // no test may ask the system's.
        json!({
            "version": 2,
            "credential_store": "file",
            "mcp": mcp,
            "addresses": addresses,
        })
        .to_string(),
    )
    .unwrap();
}

/// Where the daemon says it was set to listen.
async fn addresses(sandbox: &Sandbox) -> Vec<NetworkAddress> {
    let client = sandbox.connect().await;
    let status = client
        .request::<StatusAnswered>(&StatusParams {})
        .await
        .unwrap();
    let network = status.network.expect("the daemon was set to listen");
    assert_eq!(network.problem, None);
    network.addresses
}

/// Waits until the daemon listens on its `at`th address, and answers it.
pub(super) async fn listening(sandbox: &Sandbox, at: usize) -> String {
    sandbox
        .poll_until("the daemon to listen", async || {
            let address = addresses(sandbox).await.swap_remove(at);
            address.listening.then_some(address.address)
        })
        .await
}

/// The secret of a new token named `device`, as a device keeps one.
async fn token(sandbox: &Sandbox, device: &str) -> String {
    let made = tokio::process::Command::from(sandbox.rho("fixed"))
        .args(["daemon", "token", "rotate", device])
        .stdout(std::process::Stdio::piped())
        .output()
        .await
        .unwrap();
    assert!(made.status.success());
    String::from_utf8(made.stdout).unwrap().trim().to_owned()
}

/// A WebSocket on which a device sends whatever frames it likes.
struct Raw(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Raw {
    async fn open(address: &str, token: &str) -> Self {
        let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        Self(tokio_tungstenite::connect_async(request).await.unwrap().0)
    }

    /// Sends `frame` and reads the daemon's answer to it.
    async fn ask(&mut self, frame: impl Into<String>) -> Value {
        let frame: String = frame.into();
        self.0.send(WsMessage::Text(frame.into())).await.unwrap();
        loop {
            let answer = tokio::time::timeout(DEADLINE, self.0.next())
                .await
                .expect("the daemon answers")
                .expect("the WebSocket stays open")
                .unwrap();
            if let WsMessage::Text(text) = answer {
                let answer: Value = serde_json::from_str(&text).unwrap();
                // Not a notification.
                if answer.get("method").is_none() {
                    return answer;
                }
            }
        }
    }

    /// Reads until the WebSocket closes: the notifications before that, and
    /// the code it closed with.
    async fn goodbye(&mut self) -> (Vec<Value>, Option<CloseCode>) {
        let mut told = Vec::new();
        loop {
            let frame = tokio::time::timeout(DEADLINE, self.0.next())
                .await
                .expect("the WebSocket closes")
                .expect("a close frame comes first")
                .unwrap();
            match frame {
                WsMessage::Text(text) => {
                    let told_now: Value = serde_json::from_str(&text).unwrap();
                    told.push(told_now["method"].clone());
                }
                WsMessage::Close(close) => return (told, close.map(|close| close.code)),
                _ => {}
            }
        }
    }

    /// Whom the daemon takes this connection for: the device it names as
    /// the caller's own, and the error that refuses a method only a client
    /// on this machine may call.
    async fn taken_for(&mut self) -> (Value, Value) {
        let listed = self.ask(request("rho/device/list", json!({}))).await;
        let local = self
            .ask(request("rho/session_control/act", json!({})))
            .await;
        (
            listed["result"]["this_device"].clone(),
            local["error"]["code"].clone(),
        )
    }
}

fn request(method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string()
}

/// A person's hello, with `claims` on who opened its connection.
fn hello(claims: &Value) -> Value {
    let mut params = json!({
        "protocol": PROTOCOL_VERSION,
        "client": {"name": "network-test", "version": "0"},
        "role": "frontend",
        "capabilities": ["answer"],
    });
    for (key, value) in claims.as_object().unwrap() {
        params[key] = value.clone();
    }
    params
}

// Covers: whatever a device sends the daemon that listens itself, it stays
// the device whose token it signed in with. A reverse channel's opening
// line, with the daemon's real key, is a line the daemon cannot read, not a
// channel. A hello the relay cannot read, and so not stamp, the daemon
// cannot either, and nothing is served after it. A hello that names another
// device or a linked machine, or neither, is stamped, and so is a second
// one, which is refused. The caller never gets a method for local clients.
// Owner: the daemon's own listener, through its relay and pipe.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_cannot_pass_for_anyone_else() {
    let sandbox = Sandbox::new();
    listen_on(&sandbox, &[("127.0.0.1:0", "bridge")]).await;
    let _client = sandbox.start_daemon("fixed").await;
    let address = listening(&sandbox, 0).await;
    let token = token(&sandbox, "phone").await;
    let key = std::fs::read_dir(sandbox.isolated.rho_home().join("daemon"))
        .unwrap()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.file_name().is_some_and(|name| name == REVERSE_KEY))
        .map(|path| std::fs::read_to_string(path).unwrap())
        .expect("the daemon keeps its reverse channel key");
    let another = json!({"id": "67e55044-10b1-426f-9247-bb680e5fe0c8", "name": "mac"});

    // Before any hello, and then a hello whose JSON holds half a character.
    let mut raw = Raw::open(&address, &token).await;
    let opening = raw
        .ask(format!("rho-reverse-channel {} {another}\n", key.trim()))
        .await;
    let local = request("rho/hello", hello(&json!({"bridge_device": null})));
    let unread = local.replacen('{', r#"{"x":"\ud800","#, 1);
    let unreadable = raw.ask(unread.clone()).await;
    let after = raw.ask(request("rho/device/list", json!({}))).await;
    assert_eq!(
        [&opening, &unreadable, &after].map(|answer| answer["error"]["code"].clone()),
        [json!(-32700), json!(-32700), json!(HANDSHAKE_REQUIRED)],
        "{opening} {unreadable} {after}"
    );

    // A number past every float reads or not, as serde_json is built: the
    // hello after it is a second one or the first.
    let mut raw = Raw::open(&address, &token).await;
    raw.ask(local.replacen('{', r#"{"x":1e999,"#, 1)).await;
    raw.ask(local.clone()).await;
    assert_eq!(
        raw.taken_for().await,
        (json!("phone"), json!(LOCAL_ONLY)),
        "after a hello with 1e999"
    );

    for claims in [
        json!({}),
        json!({"bridge_device": "tablet", "bridge_generation": "0"}),
        json!({"bridge_device": null, "bridge_peer": another}),
    ] {
        let mut raw = Raw::open(&address, &token).await;
        let accepted = raw.ask(request("rho/hello", hello(&claims))).await;
        assert!(accepted.get("result").is_some(), "{claims}: {accepted}");
        let device = (json!("phone"), json!(LOCAL_ONLY));
        assert_eq!(raw.taken_for().await, device, "{claims}");

        let again = raw
            .ask(request("rho/hello", hello(&json!({"bridge_device": null}))))
            .await;
        assert!(again.get("error").is_some(), "{again}");
        let unreadable = raw.ask(unread.clone()).await;
        assert_eq!(unreadable["error"]["code"], json!(-32700));
        assert_eq!(raw.taken_for().await, device, "after {claims}");
    }
}

// Covers: an address another program has is said in the status and tried
// again until it is free, while the daemon's other address and its own
// socket serve.
// Owner: daemon_listen's address tasks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_address_is_tried_again_and_holds_up_no_other() {
    let address = HeldAddress::claim();
    let sandbox = Sandbox::new();
    let taken = std::net::TcpListener::bind(&*address).unwrap();
    listen_on(&sandbox, &[(&address, "bridge"), ("127.0.0.1:0", "bridge")]).await;
    let _client = sandbox.start_daemon("fixed").await;
    let free = listening(&sandbox, 1).await;
    assert_eq!(status_without_token(&free).await, 401);
    let waiting = sandbox
        .poll_until("the taken address to fail", async || {
            let addresses = addresses(&sandbox).await;
            addresses[0].problem.is_some().then_some(addresses)
        })
        .await;
    assert_eq!(
        waiting
            .iter()
            .map(|address| (address.listening, address.problem.is_some()))
            .collect::<Vec<_>>(),
        [(false, true), (true, false)]
    );

    drop(taken);

    assert_eq!(listening(&sandbox, 0).await, &*address);
    assert_eq!(status_without_token(&address).await, 401);
}

// Covers: a daemon that restarts tells its device so and closes its
// WebSocket as one that is done, as the bridge does, listens again where it
// was set to, and signs the device in again with the same token.
// Owner: daemon restart, with the daemon's own listener.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_daemon_serves_its_devices_again() {
    let sandbox = Sandbox::new();
    listen_on(&sandbox, &[("127.0.0.1:0", "bridge")]).await;
    let _client = sandbox.start_daemon("fixed").await;
    let before = listening(&sandbox, 0).await;
    let token = token(&sandbox, "phone").await;
    let mut held = Raw::open(&before, &token).await;
    held.ask(request("rho/hello", hello(&json!({})))).await;

    let restarted = tokio::process::Command::from(sandbox.rho("fixed"))
        .args(["daemon", "restart"])
        .status()
        .await
        .unwrap();
    assert!(restarted.success());
    assert_eq!(
        held.goodbye().await,
        (vec![json!(DAEMON_STOPPING)], Some(CloseCode::Normal))
    );

    let after = listening(&sandbox, 0).await;
    if cfg!(unix) {
        assert_eq!(after, before, "the restarted daemon took the socket over");
    }
    let mut raw = Raw::open(&after, &token).await;
    let accepted = raw.ask(request("rho/hello", hello(&json!({})))).await;
    assert!(accepted.get("result").is_some(), "{accepted}");
}

/// The file of the daemon's state directory that holds its reverse channel
/// key.
const REVERSE_KEY: &str = "reverse.key";
const HANDSHAKE_REQUIRED: i64 = rho_protocol::ErrorCode::HandshakeRequired.code();
const LOCAL_ONLY: i64 = rho_protocol::ErrorCode::LocalOnly.code();

// Covers: moving onto a later release, the daemon hands its network socket
// on, so a device that connects while the new one starts waits and is then
// served; onto another build of its own version, which may not know how to
// take the socket, it closes it and hands on what any rho takes, and the
// new daemon listens again.
// Owner: the daemon's handoff.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_later_release_is_handed_the_network_socket() {
    use std::io::Write as _;

    use super::upgrade::{fifo, held_reader, until_closed, Install};

    for (version, handed) in [("999.0.0", true), (env!("CARGO_PKG_VERSION"), false)] {
        let address = HeldAddress::claim();
        let sandbox = Sandbox::new();
        let install = Install::new();
        listen_on(&sandbox, &[(&address, "bridge")]).await;
        let (_daemon, _client) = sandbox
            .spawn_daemon(sandbox.rho_at(&install.path, "fixed"), &[])
            .await;
        assert_eq!(listening(&sandbox, 0).await, &*address);
        let gate = fifo(install.dir.path().join("gate"));
        let (_, mut notifications) = sandbox.connect_following().await;

        install.upgrade_to(version, Some(&gate));
        until_closed(&mut notifications).await;
        // The new binary waits on the gate, so nothing accepts meanwhile.
        let mut writer = held_reader(&sandbox, &gate).await;
        let connected = TcpStream::connect(&*address).await;
        assert_eq!(connected.is_ok(), handed, "{version}: {connected:?}");
        let waiting = handed.then(|| {
            let address = address.to_string();
            tokio::spawn(async move { status_without_token(&address).await })
        });
        writer.write_all(b"go\n").unwrap();

        if let Some(waiting) = waiting {
            assert_eq!(waiting.await.unwrap(), 401);
        }
        assert_eq!(listening(&sandbox, 0).await, &*address);
        assert_eq!(status_without_token(&address).await, 401);
    }
}

/// Holds the lock file at `path` until it drops, as another process that
/// hangs with it does.
fn hold_lock(path: &std::path::Path) -> std::fs::File {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .unwrap();
    fs2::FileExt::lock_exclusive(&lock).unwrap();
    lock
}

/// Runs `rho daemon ACTION`, which must do what it says in time.
async fn daemon_command(sandbox: &Sandbox, action: &str) {
    let done = tokio::process::Command::from(sandbox.rho("fixed"))
        .args(["daemon", action])
        .output()
        .await
        .unwrap();
    assert!(done.status.success(), "rho daemon {action}: {done:?}");
}

/// Waits until the process of a daemon that was stopped is gone.
async fn ended(sandbox: &Sandbox, daemon: &mut std::process::Child) {
    sandbox
        .poll_until("the daemon's process to end", async || {
            daemon.try_wait().unwrap()
        })
        .await;
}

// Covers: a daemon that cannot change the record of where it listens, as
// another process holds its lock, still restarts and stops in time. It hands
// its socket on, also when it never got to record it, and the restarted one
// listens there once it can record it.
// Owner: daemon_listen's `NetworkHandle::close`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_locked_record_holds_up_neither_a_restart_nor_a_stop() {
    let sandbox = Sandbox::new();
    listen_on(&sandbox, &[("127.0.0.1:0", "bridge")]).await;
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    drop(client);
    let before = listening(&sandbox, 0).await;
    let lock = sandbox.isolated.rho_home().join("daemon/bridge-store.lock");

    let held = hold_lock(&lock);
    daemon_command(&sandbox, "restart").await;
    // This one waits for the lock before it listens.
    daemon_command(&sandbox, "restart").await;
    drop(held);
    let after = listening(&sandbox, 0).await;
    if cfg!(unix) {
        assert_eq!(after, before, "the socket was handed on twice");
    }

    let _held = hold_lock(&lock);
    daemon_command(&sandbox, "stop").await;
    ended(&sandbox, &mut daemon).await;
}

// Covers: the service's daemon would not know which store the running one's
// environment chose, and refuse every device: turning the service on has the
// record name it, also where no service can be turned on, as a test's.
// Owner: daemon_host::service::listening.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_the_service_on_records_the_store_the_environment_chose() {
    let sandbox = Sandbox::new();
    listen_on(&sandbox, &[("127.0.0.1:0", "mcp")]).await;
    let path = sandbox.isolated.rho_home().join("daemon/network.json");
    let store = || {
        let text = std::fs::read_to_string(&path).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["credential_store"].clone()
    };
    let mut record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("credential_store");
    std::fs::write(&path, record.to_string()).unwrap();
    let (_daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let before = store();

    let turned_on = client
        .request::<rho_protocol::methods::DaemonServiceOn>(&Default::default())
        .await;

    assert!(turned_on.is_err(), "a test turned a service on");
    assert_eq!((before, store()), (Value::Null, json!("file")));
}
