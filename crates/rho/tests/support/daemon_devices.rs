//! Pairing a device from a connected client (`rho/device/pair`), through
//! the real daemon in a sandboxed home: the one-time code it mints, kept
//! hashed in the sandbox's credential store, the version-2 pairing string
//! it answers for the bridge setup recorded, and the new device redeeming
//! it on a real `rho daemon serve --http` (`POST /pair`).

use std::process::Stdio;

use futures_util::{SinkExt, StreamExt};
use pretty_assertions::assert_eq;
use rho_protocol::{
    frame_channel,
    methods::{DeviceList, DevicePair, DevicePushRegister, DevicePushUnregister, DeviceRevoke},
    AnyPairing, Client, ClientHello, ClientInfo, CodePairing, DaemonFeature, DeviceListParams,
    DevicePairParams, DevicePushRegisterParams, DevicePushRegisterResponse,
    DevicePushUnregisterParams, DeviceRevokeParams, ErrorCode, PairRequest, PairResponse,
    PushEnvironment, PAIRING_CODE_TTL_SECS,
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

/// Saves, in the sandbox's home, the bridge's service file as `rho daemon
/// bridge setup` writes it on this OS, recording that clients reach the
/// bridge at `url`, listening on `listen`. Neither holds a `-`, which the
/// record would escape.
fn install_bridge_record(sandbox: &Sandbox, url: &str, listen: &str) {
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

// Covers: a connected frontend cannot pair a device before a bridge is
// set up, since the pairing string carries where setup said devices reach
// it: the daemon refuses with `BridgeNotSetUp` and mints nothing.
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
    assert_eq!(refused.code, ErrorCode::BridgeNotSetUp.code());
    assert_eq!(store.get_secret_fresh(CODES_ACCOUNT).unwrap(), None);
}

// Covers: once setup recorded the bridge, a connected frontend, whose
// hello names `devices`, pairs a device: each pairing answers a v2 string
// for that bridge holding a fresh code that expires in 10 minutes, and
// the store keeps only the code's hash.
// Owner: daemon device pairing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connected_client_pairs_a_device_with_a_one_time_code() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let store = FileCredentialStore::with_rho_home(sandbox.isolated.rho_home()).unwrap();
    assert!(client.daemon_features().contains(&DaemonFeature::Devices));
    let bridge_url = "wss://devbox.example.com/rho/ws";
    install_bridge_record(&sandbox, bridge_url, "127.0.0.1:8766");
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
    // A bridge set up, so only the name or the caller can refuse a pairing.
    install_bridge_record(
        &sandbox,
        "wss://devbox.example.com/rho/ws",
        "127.0.0.1:8766",
    );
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

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A person's frontend connected to the bridge at `address` with bearer
/// `token`, sending a hello that claims to be device `forged`, and the
/// close code the bridge ends its WebSocket with, once it does.
async fn connect_over_bridge(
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

impl Bridge {
    async fn start() -> Self {
        let sandbox = Sandbox::new();
        let client = sandbox.start_daemon("fixed").await;
        // Port 0: the bridge binds a free port itself, and says which, so
        // nothing can take it between choosing and binding.
        let mut bridge = tokio::process::Command::from(sandbox.rho("fixed"));
        bridge
            .args(["daemon", "serve", "--http", "127.0.0.1:0"])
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
        install_bridge_record(&sandbox, &format!("ws://{address}/ws"), &address);
        tokio::spawn(async move {
            while let Ok(Some(line)) = stderr.next_line().await {
                eprintln!("bridge: {line}");
            }
        });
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
