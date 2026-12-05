//! Pairing a device from a connected client (`rho/device/pair`), through
//! the real daemon in a sandboxed home: the one-time code it mints, kept
//! hashed in the sandbox's credential store, and the version-2 pairing
//! string it answers for the bridge setup recorded.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::DevicePair, AnyPairing, DaemonFeature, DevicePairParams, ErrorCode,
    PAIRING_CODE_TTL_SECS,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};

use super::{auth::rpc_error, sessions::Sandbox};

/// The credential-store account the daemon keeps pairing codes in.
const CODES_ACCOUNT: &str = "daemon-pairing-codes";

/// Where the bridge setup records clients reach it, as #2317's service
/// file records it.
const BRIDGE_URL: &str = "wss://devbox.example.com/rho/ws";

/// Saves, in the sandbox's home, the bridge's service file as `rho daemon
/// bridge setup` writes it on this OS, recording [`BRIDGE_URL`]. Neither
/// address holds a `-`, which the record would escape.
fn install_bridge_record(sandbox: &Sandbox) {
    let record =
        format!("rho-bridge-pair {{\"url\":\"{BRIDGE_URL}\",\"listen\":\"127.0.0.1:8766\"}}");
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

    install_bridge_record(&sandbox);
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
        assert_eq!(pairing.url.as_str(), BRIDGE_URL);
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
