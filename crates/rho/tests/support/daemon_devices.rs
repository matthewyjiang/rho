//! Pairing a device from a connected client (`rho/device/pair`), through
//! the real daemon in a sandboxed home: the one-time code it mints, kept
//! hashed in the sandbox's credential store, the version-2 pairing string
//! it answers for the bridge setup recorded, and the new device redeeming
//! it on a real `rho daemon serve --http` (`POST /pair`).

use std::process::Stdio;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::DevicePair, AnyPairing, CodePairing, DaemonFeature, DevicePairParams, ErrorCode,
    PairRequest, PairResponse, PAIRING_CODE_TTL_SECS,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};
use tokio::io::{AsyncBufReadExt, BufReader};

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

// Covers: a connected frontend pairs a device: without a bridge set up the
// daemon refuses with `BridgeNotSetUp` and mints nothing; once setup
// recorded the bridge, each pairing answers a v2 string for that bridge
// holding a fresh code that expires in 10 minutes, the store keeps only
// its hash, and a name `rho daemon token` would refuse is refused. The
// hello names `devices`, and an agent's connection may not pair.
// Owner: daemon device pairing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connected_client_pairs_a_device_with_a_one_time_code() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let store = FileCredentialStore::with_rho_home(sandbox.isolated.rho_home()).unwrap();
    assert!(client.daemon_features().contains(&DaemonFeature::Devices));

    let refused = client
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await
        .map_err(rpc_error)
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::BridgeNotSetUp.code());
    assert_eq!(store.get_secret_fresh(CODES_ACCOUNT).unwrap(), None);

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
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A loopback port nothing listens on now.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

// Covers: the whole pairing through the real binaries: a connected client
// pairs a device, which redeems the code on `rho daemon serve --http` for
// a token of its own, answered `no-store`, that the bridge accepts on
// `/ws`; the same code is refused the second time.
// Owner: daemon device pairing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_device_redeems_its_code_on_the_bridge() {
    let sandbox = Sandbox::new();
    let address = format!("127.0.0.1:{}", free_port());
    install_bridge_record(&sandbox, &format!("ws://{address}/ws"), &address);
    let client = sandbox.start_daemon("fixed").await;
    let mut bridge = tokio::process::Command::from(sandbox.rho("fixed"));
    bridge
        .args(["daemon", "serve", "--http", &address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut bridge = bridge.spawn().unwrap();
    let mut stderr = BufReader::new(bridge.stderr.take().unwrap()).lines();
    tokio::time::timeout(DEADLINE, stderr.next_line())
        .await
        .expect("the bridge says where it listens")
        .unwrap();

    let paired = client
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await
        .unwrap();
    let Ok(AnyPairing::Code(pairing)) = paired.pairing.parse::<AnyPairing>() else {
        panic!("a v2 pairing string, not {:?}", paired.pairing);
    };
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let redeem = |pairing: &CodePairing| {
        http.post(pairing.redeem_url())
            .json(&PairRequest::new(&pairing.code, "Test Phone").with_platform("ios"))
            .send()
    };
    let redeemed = redeem(&pairing).await.unwrap();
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
    let opened = http
        .get(format!("http://{address}/ws"))
        .bearer_auth(&token.token)
        .send()
        .await
        .unwrap();
    let again = redeem(&pairing).await.unwrap();
    assert_eq!(
        [opened.status().as_u16(), again.status().as_u16()],
        [426, 403]
    );
}
