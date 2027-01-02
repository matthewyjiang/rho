//! A daemon that listens on the network itself, through the real binary:
//! what a device reaching it over a WebSocket can make it believe, an
//! address that cannot be listened on yet, and a restart keeping the port.

use futures_util::{SinkExt, StreamExt};
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{StatusAnswered, DAEMON_STOPPING},
    NetworkAddress, NetworkService, StatusParams, PROTOCOL_VERSION,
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
        json!({"version": 1, "mcp": mcp, "addresses": addresses}).to_string(),
    )
    .unwrap();
}

/// The bridge a sandbox's running daemon serves until it is stopped.
pub(super) struct Bridge {
    network: std::path::PathBuf,
    address: String,
}

fn network_file(sandbox: &Sandbox) -> std::path::PathBuf {
    sandbox.isolated.rho_home().join("daemon/network.json")
}

/// Changes what the daemon was set to listen on, which it follows. The bridge
/// reads its tokens from the sandbox's store, whatever the daemon's own.
fn edit_record(network: &std::path::Path, edit: impl FnOnce(&mut Vec<Value>)) {
    let mut record = match std::fs::read(network) {
        Ok(text) => serde_json::from_slice(&text).unwrap(),
        Err(_) => json!({"version": 1, "credential_store": "file", "addresses": []}),
    };
    edit(record["addresses"].as_array_mut().unwrap());
    let written = network.with_extension("new");
    std::fs::write(&written, record.to_string()).unwrap();
    std::fs::rename(&written, network).unwrap();
}

impl Bridge {
    /// Has `sandbox`'s running daemon serve the bridge on `address` too, and
    /// waits until it does.
    pub(super) async fn serve(sandbox: &Sandbox, address: &str) -> Self {
        Self::serve_behind(sandbox, address, address).await
    }

    /// [`Self::serve`], recording, as setup does for a proxy, that clients
    /// reach it at `reached`. In one write, as the daemon drops its
    /// connections to follow each.
    pub(super) async fn serve_behind(sandbox: &Sandbox, address: &str, reached: &str) -> Self {
        let bridge = Self {
            network: network_file(sandbox),
            address: address.to_owned(),
        };
        let url = format!("ws://{reached}/ws");
        bridge.record(Some(
            json!({"address": address, "serves": "bridge", "url": url}),
        ));
        sandbox
            .poll_until("the daemon to serve the bridge", async || {
                let client = sandbox.connect().await;
                let status = client.request::<StatusAnswered>(&StatusParams {}).await;
                let network = status.unwrap().network?;
                let mut addresses = network.addresses.into_iter();
                let on = addresses.find(|on| on.serves.contains(&NetworkService::Bridge))?;
                on.listening.then_some(())
            })
            .await;
        bridge
    }

    /// Has the daemon serve no bridge, and waits until it let the port go.
    pub(super) async fn stop(&self) {
        self.record(None);
        let closed = async {
            while TcpStream::connect(&self.address).await.is_ok() {
                // timing-ok: retry interval of a poll behind the DEADLINE tripwire
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(DEADLINE, closed)
            .await
            .expect("the bridge lets its port go");
    }

    /// Records `bridge` as the bridge, or none, beside what else the
    /// daemon was set to serve.
    fn record(&self, bridge: Option<Value>) {
        edit_record(&self.network, |addresses| {
            addresses.retain(|on| on["serves"] != "bridge");
            addresses.extend(bridge);
        });
    }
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
pub(super) async fn token(sandbox: &Sandbox, device: &str) -> String {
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
pub(super) struct Raw(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Raw {
    pub(super) async fn open(address: &str, token: &str) -> Self {
        let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        Self(tokio_tungstenite::connect_async(request).await.unwrap().0)
    }

    /// Sends `frame` and reads the daemon's answer to it.
    pub(super) async fn ask(&mut self, frame: impl Into<String>) -> Value {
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

pub(super) fn request(method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string()
}

/// A person's hello, with `claims` on who opened its connection.
pub(super) fn hello(claims: &Value) -> Value {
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
// the device whose token it signed in with. A line
// naming a linked machine, as a channel once opened with, is one the daemon
// cannot read. A hello the relay cannot read, and so not stamp, the daemon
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
    let another = json!({"id": "67e55044-10b1-426f-9247-bb680e5fe0c8", "name": "mac"});

    // Before any hello, and then a hello whose JSON holds half a character.
    let mut raw = Raw::open(&address, &token).await;
    let opening = raw.ask(format!("rho-reverse-channel {another}\n")).await;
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

// Covers: a running daemon follows its record without a restart. One half
// written, or that names an address it may not serve on, leaves the device
// connected and the address open, as does putting its record back; one that names a further address opens it
// and keeps the first's port; and without a record it closes both, and the
// device's WebSocket with them.
// Owner: daemon_listen's follower.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_daemon_follows_its_record() {
    let (first, second) = (HeldAddress::claim(), HeldAddress::claim());
    let sandbox = Sandbox::new();
    listen_on(&sandbox, &[(&first, "bridge")]).await;
    let _client = sandbox.start_daemon("fixed").await;
    assert_eq!(listening(&sandbox, 0).await, &*first);
    let token = token(&sandbox, "phone").await;
    let mut held = Raw::open(&first, &token).await;
    held.ask(request("rho/hello", hello(&json!({})))).await;
    let record = |addresses: Value| json!({"version": 1, "addresses": addresses}).to_string();
    let entry = |address: &str| json!({"address": address, "serves": "bridge"});
    let file = sandbox.isolated.rho_home().join("daemon/network.json");
    let log = sandbox.isolated.rho_home().join("state/logs/daemon.log");

    let served = std::fs::read(&file).unwrap();
    let both = record(json!([entry(&first), entry(&second)]));
    let unusable = [
        both[..both.len() - 2].to_owned(),
        String::new(),
        record(json!([entry("203.0.113.1:8766")])),
    ];
    for (at, unusable) in unusable.iter().enumerate() {
        std::fs::write(&file, unusable).unwrap();
        sandbox
            .poll_until("the daemon to refuse the record", async || {
                let log = std::fs::read_to_string(&log).unwrap();
                (log.matches("listens as before").count() > at).then_some(())
            })
            .await;
        assert_eq!(listening(&sandbox, 0).await, &*first, "{unusable}");
        let asked = held.ask(request("rho/device/list", json!({}))).await;
        assert!(asked.get("result").is_some(), "{unusable}: {asked}");
    }
    std::fs::write(&file, served).unwrap();
    sandbox
        .poll_until("the daemon to see its record again", async || {
            let log = std::fs::read_to_string(&log).unwrap();
            log.contains("again as the daemon listens").then_some(())
        })
        .await;
    let asked = held.ask(request("rho/device/list", json!({}))).await;
    assert!(asked.get("result").is_some(), "{asked}");

    std::fs::write(&file, &both).unwrap();
    assert_eq!(held.goodbye().await, (vec![], Some(CloseCode::Away)));
    sandbox
        .poll_until("the second address to listen", async || {
            let addresses = addresses(&sandbox).await;
            (addresses.len() == 2 && addresses.iter().all(|on| on.listening)).then_some(())
        })
        .await;
    let mut held = Raw::open(&first, &token).await;
    held.ask(request("rho/hello", hello(&json!({})))).await;
    assert_eq!(status_without_token(&second).await, 401);

    std::fs::remove_file(&file).unwrap();
    assert_eq!(held.goodbye().await, (vec![], Some(CloseCode::Away)));
    sandbox
        .poll_until("both addresses to close", async || {
            let refused =
                |address: String| async move { TcpStream::connect(address).await.is_err() };
            (refused(first.to_string()).await && refused(second.to_string()).await).then_some(())
        })
        .await;
}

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
