//! Pairing a device from a connected client (`rho/device/pair`), through
//! the real daemon in a sandboxed home: the one-time code it mints, kept
//! hashed in the sandbox's credential store, the version-2 pairing string
//! it answers for the bridge setup recorded, and the new device redeeming
//! it on a real `rho daemon serve --http` (`POST /pair`). Also the
//! deprecated `rho daemon bridge pair`, which pairs with that bridge too.

use std::process::Stdio;

use futures_util::{SinkExt, StreamExt};
use pretty_assertions::assert_eq;
use rho_protocol::{
    frame_channel,
    methods::{
        DeviceList, DevicePair, DevicePushRegister, DevicePushUnregister, DeviceRevoke, Status,
    },
    AnyPairing, Client, ClientHello, ClientInfo, CodePairing, CredentialStoreKind, DaemonFeature,
    DeviceListParams, DevicePairParams, DevicePushRegisterParams, DevicePushRegisterResponse,
    DevicePushUnregisterParams, DeviceRevokeParams, ErrorCode, PairRequest, PairResponse,
    PushEnvironment, StatusParams, PAIRING_CODE_TTL_SECS,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest, http::HeaderValue, protocol::frame::coding::CloseCode,
    Message as WsMessage,
};

use super::{
    auth::rpc_error,
    sessions::{Sandbox, DEADLINE},
};

/// The credential-store account the daemon keeps pairing codes in.
const CODES_ACCOUNT: &str = "daemon-pairing-codes";

/// The credential-store account the bridge's tokens are in.
const TOKENS_ACCOUNT: &str = "daemon-http-tokens";

/// Saves, in the sandbox's home, the bridge's service file as `rho daemon
/// bridge setup` writes it on this OS, recording that clients reach the
/// bridge at `url`, listening on `listen`. Neither holds a `-`, which the
/// record would escape.
pub(super) fn install_bridge_record(sandbox: &Sandbox, url: &str, listen: &str) {
    let record = format!("rho-bridge-pair {{\"url\":\"{url}\",\"listen\":\"{listen}\"}}");
    let written = "Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it.";
    let home = &sandbox.isolated.home;
    let (path, text) = if cfg!(target_os = "macos") {
        (
            home.join("Library/LaunchAgents/dev.rho.daemon-http.plist"),
            format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- {written} -->\n<!-- {record} -->\n<plist version=\"1.0\">\n</plist>\n"),
        )
    } else {
        (
            home.join(".config/systemd/user/rho-daemon-http.service"),
            format!("# {written}\n# {record}\n[Unit]\n"),
        )
    };
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Records, as `rho daemon serve` does once it listens on `listening`,
/// that the bridge reads its tokens from the sandbox's `credential_store`
/// (`file` or `os`), with this test standing for the running bridge.
pub(super) fn record_bridge(sandbox: &Sandbox, credential_store: &str, listening: &str) {
    let state_dir = sandbox.isolated.rho_home().join("daemon");
    std::fs::create_dir_all(&state_dir).unwrap();
    let pid = std::process::id();
    std::fs::write(
        state_dir.join("bridge-store.json"),
        format!(
            r#"{{"credential_store":"{credential_store}","pid":{pid},"listening":[{{"pid":{pid},"address":"{listening}"}}]}}"#
        ),
    )
    .unwrap();
}

// Covers: a connected frontend cannot pair a device before a bridge is
// set up, since the pairing string carries where setup said devices reach
// it, nor before a bridge recorded which credential store it reads, where
// the code must go: the daemon refuses with `BridgeNotSetUp` and mints
// nothing.
// Owner: daemon device pairing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_needs_a_bridge_set_up() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let store = FileCredentialStore::with_rho_home(sandbox.isolated.rho_home()).unwrap();
    let refused = client
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await
        .map_err(rpc_error)
        .unwrap_err();
    install_bridge_record(
        &sandbox,
        "wss://devbox.example.com/rho/ws",
        "127.0.0.1:8766",
    );
    let unrecorded = client
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await
        .map_err(rpc_error)
        .unwrap_err();
    assert_eq!(
        [refused.code, unrecorded.code],
        [ErrorCode::BridgeNotSetUp.code(); 2]
    );
    assert_eq!(store.get_secret_fresh(CODES_ACCOUNT).unwrap(), None);
}

// Covers: the deprecated `rho daemon bridge pair` still pairs with the
// bridge setup recorded, through the real binaries: its stdout is only the
// v1 pairing string a script reads, whose token opens the bridge, and the
// note naming `rho machines pair` goes to stderr.
// Owner: CLI process (bridge pair).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deprecated_bridge_pair_keeps_stdout_to_the_pairing_string() {
    let sandbox = Sandbox::new();
    let (_bridge, address) = serve_bridge(&sandbox).await;
    let mut pair = sandbox.rho("fixed");
    pair.args(["daemon", "bridge", "pair", "laptop"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let paired = pair.output().unwrap();
    assert!(paired.status.success(), "{paired:?}");
    let stdout = String::from_utf8(paired.stdout).unwrap();
    let line = stdout
        .strip_suffix('\n')
        .unwrap_or_else(|| panic!("{stdout:?}"));
    let Ok(AnyPairing::Token(pairing)) = line.parse::<AnyPairing>() else {
        panic!("only a v1 pairing string on stdout, not {stdout:?}");
    };
    assert_eq!(pairing.url.as_str(), format!("ws://{address}/ws"));
    let stderr = String::from_utf8(paired.stderr).unwrap();
    assert!(stderr.contains("`rho machines pair"), "{stderr}");
    let (client, _) = connect_over_bridge(&address, pairing.token.secret(), "laptop").await;
    client.request::<Status>(&StatusParams {}).await.unwrap();
}

// Covers: a bridge that serves, as it recorded, where this machine cannot
// connect, as NetBird on macOS leaves a machine's own address: `rho daemon
// bridge pair` still prints the pairing string on stdout, and says on
// stderr that this machine could not reach the bridge there. A loopback
// port this test listens on but never answers stands for that address.
// Owner: CLI process (bridge pair) and the bridge self-check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bridge_pair_prints_the_string_when_this_machine_cannot_reach_its_bridge() {
    let sandbox = Sandbox::new();
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = &silent.local_addr().unwrap().to_string();
    install_bridge_record(&sandbox, &format!("ws://{address}/ws"), address);
    record_bridge(&sandbox, "file", address);
    let mut pair = tokio::process::Command::from(sandbox.rho("fixed"));
    pair.args(["daemon", "bridge", "pair", "laptop"])
        .kill_on_drop(true);
    let paired = tokio::time::timeout(DEADLINE, pair.output())
        .await
        .expect("rho daemon bridge pair ends")
        .unwrap();
    assert!(paired.status.success(), "{paired:?}");
    let stdout = String::from_utf8(paired.stdout).unwrap();
    let Ok(AnyPairing::Token(pairing)) = stdout.trim_end().parse::<AnyPairing>() else {
        panic!("only a v1 pairing string on stdout, not {stdout:?}");
    };
    assert_eq!(pairing.url.as_str(), format!("ws://{address}/ws"));
    let stderr = String::from_utf8(paired.stderr).unwrap();
    assert!(
        stderr.lines().any(|line| line.starts_with(&format!(
            "this machine could not reach its bridge on {address}: "
        ))),
        "{stderr}"
    );
}

// Covers: `rho daemon bridge pair` rotates nothing for a bridge that
// would refuse the new token: one whose record is stale, as a refused
// connection shows, or one that reads another credential store.
// Owner: CLI process (bridge pair) and the bridge self-check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bridge_pair_rotates_nothing_for_a_bridge_that_would_refuse_the_token() {
    // Port 1 (tcpmux), which nothing serves, so a connection there is
    // refused. A port held bound without listening is no stand-in: macOS
    // leaves a connection to it unanswered.
    let refusing = std::net::SocketAddr::from(([127, 0, 0, 1], 1));
    // Answers anything, as a bridge does.
    let answering = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let answering_at = answering.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = answering.accept().await {
            let _ = tokio::io::AsyncWriteExt::write_all(
                &mut stream,
                b"HTTP/1.1 204 No Content\r\n\r\n",
            )
            .await;
        }
    });
    let cases = [("file", refusing), ("os", answering_at)];
    for (credential_store, address) in cases {
        let sandbox = Sandbox::new();
        let address = address.to_string();
        install_bridge_record(&sandbox, &format!("ws://{address}/ws"), &address);
        record_bridge(&sandbox, credential_store, &address);
        let mut pair = tokio::process::Command::from(sandbox.rho("fixed"));
        pair.args(["daemon", "bridge", "pair", "laptop"])
            .kill_on_drop(true);
        let refused = tokio::time::timeout(DEADLINE, pair.output())
            .await
            .expect("rho daemon bridge pair ends")
            .unwrap();
        let store = FileCredentialStore::with_rho_home(sandbox.isolated.rho_home()).unwrap();
        assert_eq!(
            (
                refused.status.success(),
                refused.stdout,
                store.get_secret_fresh(TOKENS_ACCOUNT).unwrap()
            ),
            (false, Vec::new(), None),
            "{credential_store} at {address}: {}",
            String::from_utf8_lossy(&refused.stderr)
        );
    }
}

// Covers: once setup recorded where devices reach the bridge, and the
// bridge its credential store, a connected frontend, whose hello names
// `devices`, pairs a device: each pairing answers a v2 string for that
// bridge holding a fresh code that expires in 10 minutes, and the store
// keeps only the code's hash.
// Owner: daemon device pairing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connected_client_pairs_a_device_with_a_one_time_code() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let store = FileCredentialStore::with_rho_home(sandbox.isolated.rho_home()).unwrap();
    assert!(client.daemon_features().contains(&DaemonFeature::Devices));
    let bridge_url = "wss://devbox.example.com/rho/ws";
    install_bridge_record(&sandbox, bridge_url, "127.0.0.1:8766");
    record_bridge(&sandbox, "file", "127.0.0.1:8766");
    let before = unix_now();
    let mut codes = Vec::new();
    for params in [
        DevicePairParams::unnamed(),
        DevicePairParams::named("phone"),
    ] {
        let paired = client.request::<DevicePair>(&params).await.unwrap();
        let after = unix_now();
        assert!(
            (before + PAIRING_CODE_TTL_SECS..=after + PAIRING_CODE_TTL_SECS)
                .contains(&paired.expires_at),
            "{paired:?}"
        );
        let Ok(AnyPairing::Code(pairing)) = paired.pairing.parse::<AnyPairing>() else {
            panic!("a v2 pairing string, not {:?}", paired.pairing);
        };
        assert_eq!(pairing.url.as_str(), bridge_url);
        codes.push(pairing.code);
    }
    assert_ne!(codes[0], codes[1]);
    let saved = store.get_secret_fresh(CODES_ACCOUNT).unwrap().unwrap();
    for code in &codes {
        assert!(!saved.contains(code.secret()), "{saved}");
    }
}

// Covers: no pairing mints a code for a name `rho daemon token` would
// refuse, and an agent's connection may not pair at all, so a session
// cannot mint itself a full-access credential.
// Owner: daemon device pairing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_name_or_an_agent_cannot_pair() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let store = FileCredentialStore::with_rho_home(sandbox.isolated.rho_home()).unwrap();
    // A bridge set up and recorded, so only the name or the caller can
    // refuse a pairing.
    install_bridge_record(
        &sandbox,
        "wss://devbox.example.com/rho/ws",
        "127.0.0.1:8766",
    );
    record_bridge(&sandbox, "file", "127.0.0.1:8766");
    let bad_name = client
        .request::<DevicePair>(&DevicePairParams::named("has space"))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    let agent = sandbox
        .connect_as_agent()
        .await
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await
        .map_err(rpc_error)
        .unwrap_err();
    assert_eq!(
        [bad_name.code, agent.code],
        [
            ErrorCode::InvalidParams.code(),
            ErrorCode::CapabilityRequired.code()
        ]
    );
    assert_eq!(store.get_secret_fresh(CODES_ACCOUNT).unwrap(), None);
}

// Covers: a device call that changes nothing leaves the store the bridge
// recorded unwritten: revoking a name no device holds saves nothing.
// Owner: the daemon's device methods, whose writes go through
// `token_store::update_in` to the store `bridge_store::open` picks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoke_that_revokes_nothing_writes_nothing() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    install_bridge_record(
        &sandbox,
        "wss://devbox.example.com/rho/ws",
        "127.0.0.1:8766",
    );
    record_bridge(&sandbox, "file", "127.0.0.1:8766");
    // A pairing, so the store's file exists.
    client
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await
        .unwrap();
    let secrets = sandbox.isolated.rho_home().join("credentials/secrets.json");
    // Long ago, so any write moves it. Read back by path, as the store
    // replaces the file on a write.
    let planted = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::File::options()
        .write(true)
        .open(&secrets)
        .unwrap()
        .set_modified(planted)
        .unwrap();
    let modified = || std::fs::metadata(&secrets).unwrap().modified().unwrap();
    assert_eq!(modified(), planted);

    let revoked = client
        .request::<DeviceRevoke>(&DeviceRevokeParams::new("nobody"))
        .await
        .unwrap();
    assert_eq!((revoked.revoked, modified()), (false, planted));
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A person's frontend connected to the bridge at `address` with bearer
/// `token`, sending a hello that claims to be device `forged`, and the
/// close code the bridge ends its WebSocket with, once it does.
pub(super) async fn connect_over_bridge(
    address: &str,
    token: &str,
    forged: &str,
) -> (Client, tokio::task::JoinHandle<Option<CloseCode>>) {
    let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
    request.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    let (ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    let (mut sink, mut stream) = ws.split();
    let (frames, incoming, mut outgoing) = frame_channel();
    let closed = tokio::spawn(async move {
        while let Some(Ok(message)) = stream.next().await {
            match message {
                WsMessage::Text(text) => {
                    if incoming.send(text.to_string()).is_err() {
                        break;
                    }
                }
                WsMessage::Close(close) => return close.map(|frame| frame.code),
                _ => {}
            }
        }
        None
    });
    let forged = forged.to_owned();
    tokio::spawn(async move {
        while let Some(frame) = outgoing.recv().await {
            // A client that claims a device on its hello, which the bridge
            // must replace.
            let frame = match serde_json::from_str::<serde_json::Value>(&frame) {
                Ok(mut value) if value["method"] == "rho/hello" => {
                    value["params"]["bridge_device"] = serde_json::Value::from(forged.as_str());
                    value.to_string()
                }
                _ => frame,
            };
            if sink.send(WsMessage::Text(frame.into())).await.is_err() {
                break;
            }
        }
    });
    let hello = ClientHello::frontend(ClientInfo {
        name: "devices-test".to_owned(),
        version: "0.1.0".to_owned(),
    });
    let (client, _, _) = Client::handshake(frames, hello).await.unwrap();
    (client, closed)
}

// Covers: through the real binaries, a new device redeems its code on
// `rho daemon serve --http` for a token of its own, answered `no-store`,
// which the bridge authenticates; the same code is refused the second
// time.
// Owner: daemon device pairing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_device_redeems_its_code_on_the_bridge() {
    let bridge = Bridge::start().await;
    let pairing = bridge.pair().await;
    let redeem = || {
        bridge
            .http
            .post(pairing.redeem_url())
            .json(&PairRequest::new(&pairing.code, "Test Phone").with_platform("ios"))
            .send()
    };
    let redeemed = redeem().await.unwrap();
    assert_eq!(
        (
            redeemed.status().as_u16(),
            redeemed
                .headers()
                .get("cache-control")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        ),
        (200, Some("no-store".to_owned()))
    );
    let token: PairResponse = redeemed.json().await.unwrap();
    assert_eq!(token.name, "Test-Phone");
    // An upgrade-less GET the bridge authenticated asks for the upgrade.
    let opened = bridge
        .http
        .get(format!("http://{}/ws", bridge.address))
        .bearer_auth(&token.token)
        .send()
        .await
        .unwrap();
    let again = redeem().await.unwrap();
    assert_eq!(
        [opened.status().as_u16(), again.status().as_u16()],
        [426, 403]
    );
}

// Covers: over the bridge, a device lists itself as "this device",
// connected, seen and paired from the platform it redeemed with, even
// though its hello claimed another device's name; a caller connected
// directly, as over ssh, has no device.
// Owner: daemon device list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_lists_itself_through_the_bridge() {
    let bridge = Bridge::start().await;
    let (phone, name, _) = bridge
        .device(
            "Test Phone",
            /*platform*/ Some("ios"),
            /*forged*/ "rho-ui",
        )
        .await;
    // The bridge records the device seen as its first token check runs,
    // beside the relay, so the list may be asked before that write lands.
    let listed = bridge
        .sandbox
        .poll_until("the bridge to record the device seen", async || {
            let listed = phone
                .request::<DeviceList>(&DeviceListParams::default())
                .await
                .unwrap();
            listed
                .devices
                .iter()
                .all(|device| device.last_seen.is_some())
                .then_some(listed)
        })
        .await;
    assert_eq!(listed.this_device.as_deref(), Some(name.as_str()));
    let [device] = listed.devices.as_slice() else {
        panic!("one paired device, not {listed:?}");
    };
    assert_eq!(
        (
            device.name.as_str(),
            device.platform.as_deref(),
            device.connected,
            device.paired_at.is_some(),
            device.last_seen.is_some(),
        ),
        ("Test-Phone", Some("ios"), true, true, true)
    );
    let local = bridge
        .client
        .request::<DeviceList>(&DeviceListParams::default())
        .await
        .unwrap();
    assert_eq!(local.this_device, None);
}

// Covers: a device, over the bridge, opens a session in the mode it asks
// for, Bypass included, as a mode change it sends sets any: what a person's
// client on this machine gets.
// Owner: daemon session new, from a paired device.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_opens_a_session_in_the_mode_it_asks_for() {
    use rho_protocol::{
        methods::SessionNewQueried, PermissionMode, SessionNewParams, SessionNewQuery, SessionSetup,
    };

    let bridge = Bridge::start().await;
    let (phone, _, _) = bridge
        .device(
            "Test Phone",
            /*platform*/ None,
            /*forged*/ "rho-ui",
        )
        .await;
    let query = SessionNewQuery::from(SessionNewParams {
        cwd: bridge.sandbox.workspace.clone(),
        environment: bridge.sandbox.client_environment(),
        agent: None,
        setup: SessionSetup::default(),
        parent: None,
        grant: None,
        worktree: false,
    })
    .permission_mode(PermissionMode::Bypass);

    let opened = phone.request::<SessionNewQueried>(&query).await.unwrap();

    assert_eq!(
        opened.options.permission_mode.current,
        PermissionMode::Bypass
    );
}

// Covers: a device revoking itself gets the answer, then the bridge closes
// its WebSocket with `Policy`, and the device is gone from the list.
// Owner: daemon device revoke.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_device_is_cut_off_after_the_answer() {
    let bridge = Bridge::start().await;
    let (phone, name, phone_closed) = bridge
        .device("Test Phone", /*platform*/ None, /*forged*/ "")
        .await;
    let revoked = phone
        .request::<DeviceRevoke>(&DeviceRevokeParams::new(&name))
        .await
        .unwrap();
    assert!(revoked.revoked);
    // Closed at the bridge's next re-check, 5 s apart.
    let closed = tokio::time::timeout(DEADLINE, phone_closed)
        .await
        .expect("the bridge closes a revoked device's WebSocket")
        .unwrap();
    assert_eq!(closed, Some(CloseCode::Policy));
    let after = bridge
        .client
        .request::<DeviceList>(&DeviceListParams::default())
        .await
        .unwrap();
    assert_eq!(after.devices, []);
}

/// A daemon and a real `rho daemon serve --http` in a sandbox whose bridge
/// setup recorded where devices reach it, with a frontend connected to the
/// daemon directly, as over ssh.
struct Bridge {
    sandbox: Sandbox,
    client: Client,
    address: String,
    http: reqwest::Client,
    _bridge: tokio::process::Child,
}

/// Starts `rho daemon serve --http` in `sandbox` and records it as setup
/// would; the bridge and its address. It binds port 0, a free port it
/// picks itself and then says, so nothing can take it between choosing
/// and binding.
pub(super) async fn serve_bridge(sandbox: &Sandbox) -> (tokio::process::Child, String) {
    serve_bridge_at(sandbox, "127.0.0.1:0").await
}

/// [`serve_bridge`] on `address`, as to start a stopped bridge again where
/// it listened.
pub(super) async fn serve_bridge_at(
    sandbox: &Sandbox,
    address: &str,
) -> (tokio::process::Child, String) {
    let mut bridge = tokio::process::Command::from(sandbox.rho("fixed"));
    bridge
        .args(["daemon", "serve", "--http", address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut bridge = bridge.spawn().unwrap();
    let mut stderr = BufReader::new(bridge.stderr.take().unwrap()).lines();
    let listening = tokio::time::timeout(DEADLINE, stderr.next_line())
        .await
        .expect("the bridge says where it listens")
        .unwrap()
        .expect("the bridge's stderr stays open");
    let address = listening
        .strip_prefix("rho daemon serve listening on ws://")
        .and_then(|rest| rest.strip_suffix("/ws"))
        .unwrap_or_else(|| panic!("not where the bridge listens: {listening:?}"))
        .to_owned();
    install_bridge_record(sandbox, &format!("ws://{address}/ws"), &address);
    tokio::spawn(async move {
        while let Ok(Some(line)) = stderr.next_line().await {
            eprintln!("bridge: {line}");
        }
    });
    (bridge, address)
}

impl Bridge {
    async fn start() -> Self {
        let sandbox = Sandbox::new();
        let client = sandbox.start_daemon("fixed").await;
        let (bridge, address) = serve_bridge(&sandbox).await;
        let _ = rustls::crypto::ring::default_provider().install_default();
        Self {
            sandbox,
            client,
            address,
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            _bridge: bridge,
        }
    }

    /// A fresh pairing from the directly connected frontend.
    async fn pair(&self) -> CodePairing {
        let paired = self
            .client
            .request::<DevicePair>(&DevicePairParams::unnamed())
            .await
            .unwrap();
        let Ok(AnyPairing::Code(pairing)) = paired.pairing.parse::<AnyPairing>() else {
            panic!("a v2 pairing string, not {:?}", paired.pairing);
        };
        pairing
    }

    /// A device calling itself `name`, on `platform`, paired and connected
    /// through the bridge with a hello claiming to be device `forged`; its
    /// token's name; and the close code its WebSocket ends with.
    async fn device(
        &self,
        name: &str,
        platform: Option<&str>,
        forged: &str,
    ) -> (Client, String, tokio::task::JoinHandle<Option<CloseCode>>) {
        let pairing = self.pair().await;
        let mut request = PairRequest::new(&pairing.code, name);
        if let Some(platform) = platform {
            request = request.with_platform(platform);
        }
        let token: PairResponse = self
            .http
            .post(pairing.redeem_url())
            .json(&request)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let (client, closed) = connect_over_bridge(&self.address, &token.token, forged).await;
        (client, token.name, closed)
    }
}

// Covers: a device registers for push only as itself, through the bridge,
// before push is set up, which the hello does not name yet:
// a direct connection, over ssh or local, is refused with
// `NotABridgeDevice`; a bad key, and a token that would change a sender's
// URL path, are refused; the list shows the
// registration; a push token another device registered moves to the
// registering one; unregistering clears it, and so does revoking the
// device.
// Owner: daemon device push registration.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_registers_itself_for_push() {
    let bridge = Bridge::start().await;
    // Registering is served before push is set up; nothing is sent until.
    assert!(!bridge
        .client
        .daemon_features()
        .contains(&DaemonFeature::Push));
    let (phone, phone_name, _) = bridge
        .device("Phone", /*platform*/ None, /*forged*/ "")
        .await;
    let (tablet, tablet_name, _) = bridge
        .device("Tablet", /*platform*/ None, /*forged*/ "")
        .await;
    let key = "QxDul9iMwfCIpVdsd6sM9cOseX89lROcbIS1QpxZZio";
    let register = |token: &str, key: &str| {
        DevicePushRegisterParams::new(token, PushEnvironment::Sandbox, key)
    };

    let direct = bridge
        .client
        .request::<DevicePushRegister>(&register("apns-1", key))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    let bad_key = phone
        .request::<DevicePushRegister>(&register("apns-1", "short"))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    // A sender puts the token in APNs's URL path.
    let path_token = phone
        .request::<DevicePushRegister>(&register("../other?x", key))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    assert_eq!(
        [direct.code, bad_key.code, path_token.code],
        [
            ErrorCode::NotABridgeDevice.code(),
            ErrorCode::InvalidParams.code(),
            ErrorCode::InvalidParams.code()
        ]
    );

    let first = phone
        .request::<DevicePushRegister>(&register("apns-1", key))
        .await
        .unwrap();
    assert_eq!(first, DevicePushRegisterResponse::registered(&phone_name));
    let moved = tablet
        .request::<DevicePushRegister>(&register("apns-1", key))
        .await
        .unwrap();
    assert_eq!(
        moved,
        DevicePushRegisterResponse::registered(&tablet_name)
            .with_moved_from(Some(phone_name.clone()))
    );
    let pushes =
        |listed: rho_protocol::DeviceListResponse| -> Vec<(String, Option<PushEnvironment>)> {
            listed
                .devices
                .into_iter()
                .map(|device| (device.name, device.push))
                .collect()
        };
    let list = async || {
        bridge
            .client
            .request::<DeviceList>(&DeviceListParams::default())
            .await
    };
    assert_eq!(
        pushes(list().await.unwrap()),
        [
            (phone_name.clone(), None),
            (tablet_name.clone(), Some(PushEnvironment::Sandbox)),
        ]
    );

    let unregistered = tablet
        .request::<DevicePushUnregister>(&DevicePushUnregisterParams::default())
        .await
        .unwrap();
    let again = tablet
        .request::<DevicePushUnregister>(&DevicePushUnregisterParams::default())
        .await
        .unwrap();
    assert_eq!(
        [unregistered.unregistered, again.unregistered],
        [true, false]
    );
    phone
        .request::<DevicePushRegister>(&register("apns-2", key))
        .await
        .unwrap();
    bridge
        .client
        .request::<DeviceRevoke>(&DeviceRevokeParams::new(&phone_name))
        .await
        .unwrap();
    assert_eq!(pushes(list().await.unwrap()), [(tablet_name, None)]);
}

/// A P-256 key in the shape of Apple's `.p8` files, made for these tests;
/// it signs nothing outside them.
const TEST_P8: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgGy8N8oPYOAPl2DSL
JSjIMNCZSB2LUW/TTl3UcfAJY7ihRANCAAR0i0WJ8MPUJ/Lm1mZtTVD/8FxHZTj0
+xbmUklmcKwMFJbd4LiFNfmKmWYgXhX/tCSsTnHbqQ/MAF4AbsUUJCRd
-----END PRIVATE KEY-----
";

/// Runs `rho daemon push ARGS` in the sandbox: whether it succeeded, and
/// what it printed.
fn rho_push(sandbox: &Sandbox, args: &[&str]) -> (bool, String) {
    let output = sandbox
        .rho("fixed")
        .args(["daemon", "push"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

// Covers: push setup and remove change a running daemon without a
// restart: the hello names `push` from the connection after setup and no
// longer after remove, which leaves no entry in the store, while the first
// connection, and every turn, carry on; the key goes only into the
// credential store, never config.toml; a
// key that is not a .p8 is refused before anything is saved; and the CLI
// without a daemon just writes the store, which the next daemon reads.
// Owner: daemon push setup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_setup_and_remove_reach_a_running_daemon_without_a_restart() {
    let sandbox = Sandbox::new();
    // The daemon's store is the one its config names, as a user sets it;
    // `rho daemon push` writes there whatever its shell's
    // `RHO_CREDENTIAL_STORE` says.
    sandbox.set_config("bypass", "");
    let config = std::fs::read_to_string(&sandbox.isolated.config_path).unwrap();
    std::fs::write(
        &sandbox.isolated.config_path,
        config.replace("[behavior]\n", "[behavior]\ncredential_store = \"file\"\n"),
    )
    .unwrap();
    let key = sandbox.isolated.home.join("AuthKey_ABC123DEFG.p8");
    std::fs::write(&key, TEST_P8).unwrap();
    let key = key.display().to_string();
    let setup = [
        "setup",
        "--key",
        &key,
        "--key-id",
        "ABC123DEFG",
        "--team-id",
        "TEAM456HIJ",
        "--topic",
        "com.matthewyjiang.rho",
    ];

    // No daemon: setup writes the store; the next daemon starts with it.
    let (saved, said) = rho_push(&sandbox, &setup);
    assert!(saved, "{said}");
    let first = sandbox.start_daemon("fixed").await;
    let started = daemon_pid(&first).await;
    // The daemon reads push's setup beside serving: a hello soon names it.
    sandbox
        .poll_until("a hello to name push", async || {
            let client = sandbox.connect().await;
            client
                .daemon_features()
                .contains(&DaemonFeature::Push)
                .then_some(())
        })
        .await;

    let (removed, said) = rho_push(&sandbox, &["remove"]);
    assert!(removed, "{said}");
    let after_remove = sandbox.connect().await;
    assert!(!after_remove
        .daemon_features()
        .contains(&DaemonFeature::Push));
    // Removed means no entry, which a daemon would read at every start.
    let store = FileCredentialStore::with_rho_home(sandbox.isolated.rho_home()).unwrap();
    assert_eq!(store.get_secret_fresh("daemon-push-apns").unwrap(), None);

    let not_a_key = sandbox.isolated.home.join("not-a-key.p8");
    std::fs::write(&not_a_key, "hello").unwrap();
    let mut bad = setup;
    let not_a_key = not_a_key.display().to_string();
    bad[2] = &not_a_key;
    let (refused, _) = rho_push(&sandbox, &bad);
    assert!(!refused);
    assert!(!sandbox
        .connect()
        .await
        .daemon_features()
        .contains(&DaemonFeature::Push));

    let (saved, said) = rho_push(&sandbox, &setup);
    assert!(saved, "{said}");
    let after_setup = sandbox.connect().await;
    assert!(after_setup.daemon_features().contains(&DaemonFeature::Push));
    // The same daemon, and the first connection still answers.
    assert_eq!(
        [daemon_pid(&after_setup).await, daemon_pid(&first).await],
        [started, started]
    );

    let config = std::fs::read_to_string(&sandbox.isolated.config_path).unwrap();
    assert!(!config.contains("PRIVATE KEY") && !config.contains("ABC123DEFG"));
}

/// The pid of the daemon `client` reaches, which fails if it does not
/// answer.
async fn daemon_pid(client: &Client) -> u32 {
    client
        .request::<rho_protocol::methods::Status>(&rho_protocol::StatusParams {})
        .await
        .expect("the connection answers")
        .pid
}

// Covers: the bridge reads its tokens from the store its own
// RHO_CREDENTIAL_STORE picks, which the daemon it auto-starts does not
// inherit (#1779), so the daemon's own store is another. Pairing, listing
// and revoking act on the bridge's store anyway: a code the daemon mints
// redeems on the bridge, the new device registers for push as paired, and
// once it is revoked the bridge closes its WebSocket and refuses its token
// on the next upgrade, even after a second bridge on another store failed
// to start.
// Owner: daemon device pairing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn devices_act_on_the_store_of_the_bridge_that_started_the_daemon() {
    let sandbox = Sandbox::new();
    // The sandbox runs every rho with RHO_CREDENTIAL_STORE=file, as setup
    // writes it into the bridge's service.
    let (_bridge, address) = serve_bridge(&sandbox).await;
    // A device paired on the bridge's machine, as `rho daemon bridge pair`
    // does, whose connection starts the daemon.
    let mut rotate = sandbox.rho("fixed");
    rotate
        .args(["daemon", "token", "rotate", "desk"])
        .stdout(Stdio::piped());
    let rotated = rotate.output().unwrap();
    assert!(rotated.status.success(), "{rotated:?}");
    let desk_token = String::from_utf8(rotated.stdout).unwrap();
    let (desk, _) = connect_over_bridge(&address, desk_token.trim(), "desk").await;
    let daemon_store = desk.request::<Status>(&StatusParams {}).await.unwrap();
    assert_eq!(daemon_store.credential_store.store, CredentialStoreKind::Os);

    let paired = desk
        .request::<DevicePair>(&DevicePairParams::named("phone"))
        .await
        .unwrap();
    let Ok(AnyPairing::Code(pairing)) = paired.pairing.parse::<AnyPairing>() else {
        panic!("a v2 pairing string, not {:?}", paired.pairing);
    };
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let redeemed = http
        .post(pairing.redeem_url())
        .json(&PairRequest::new(&pairing.code, "Test Phone"))
        .send()
        .await
        .unwrap();
    assert_eq!(redeemed.status().as_u16(), 200);
    let phone_token: PairResponse = redeemed.json().await.unwrap();
    let (phone, phone_closed) = connect_over_bridge(&address, &phone_token.token, "phone").await;
    // Kept beside the device's token, which the daemon finds there.
    let registered = phone
        .request::<DevicePushRegister>(&DevicePushRegisterParams::new(
            "apns-1",
            PushEnvironment::Sandbox,
            "QxDul9iMwfCIpVdsd6sM9cOseX89lROcbIS1QpxZZio",
        ))
        .await
        .unwrap();
    assert_eq!(registered, DevicePushRegisterResponse::registered("phone"));

    // A second bridge, on the OS store, that cannot listen where the first
    // does: it must leave the first one's record.
    let second = sandbox
        .rho("fixed")
        .env("RHO_CREDENTIAL_STORE", "os")
        .args(["daemon", "serve", "--http", &address])
        .status()
        .unwrap();
    assert!(!second.success());

    let revoked = desk
        .request::<DeviceRevoke>(&DeviceRevokeParams::new("phone"))
        .await
        .unwrap();
    assert!(revoked.revoked);
    let closed = tokio::time::timeout(DEADLINE, phone_closed)
        .await
        .expect("the bridge closes a revoked device's WebSocket")
        .unwrap();
    let upgrade = http
        .get(format!("http://{address}/ws"))
        .bearer_auth(&phone_token.token)
        .send()
        .await
        .unwrap();
    let listed = desk
        .request::<DeviceList>(&DeviceListParams::default())
        .await
        .unwrap();
    let names: Vec<_> = listed
        .devices
        .iter()
        .map(|device| device.name.as_str())
        .collect();
    assert_eq!(
        (closed, upgrade.status().as_u16(), names),
        (Some(CloseCode::Policy), 401, vec!["desk"])
    );
}
