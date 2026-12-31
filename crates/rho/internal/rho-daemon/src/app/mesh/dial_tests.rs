use std::time::Duration;

use pretty_assertions::assert_eq;
use rho_protocol::{BridgeUrl, DaemonId};
use tokio::{net::TcpListener, task::JoinSet};

use super::{
    check_machine, dial, handshake, websocket_beside, DialBudget, DialFailed, DialStop, Endpoint,
    PEER_ENDPOINT,
};
use rho_daemon_link::machines_client::CONNECT_TIMEOUT;

// Covers: a linked machine's `/peer` is dialed beside its bridge's
// WebSocket, over TLS exactly when the bridge's address is `wss://`, and
// under the same path prefix as a bridge behind a proxy.
// Owner: mesh::dial.
#[test]
fn the_peer_websocket_is_beside_the_bridges() {
    let cases = [
        ("ws://100.75.54.239:8766/ws", "ws://100.75.54.239:8766/peer"),
        ("ws://[::1]:8766/ws", "ws://[::1]:8766/peer"),
        (
            "wss://devbox.example.com/rho/ws",
            "wss://devbox.example.com/rho/peer",
        ),
    ];
    for (bridge, peer) in cases {
        let url: BridgeUrl = bridge.parse().unwrap();
        assert_eq!(websocket_beside(&url, PEER_ENDPOINT), peer, "{bridge}");
    }
}

const PEER: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

/// Each step here waits on something that never answers, so it stops at
/// that step whatever the budget; this one keeps the test short.
/// The budget for an address that takes no connection: only connecting
/// can run out.
const UNREACHED: DialBudget = DialBudget {
    connect: Duration::from_millis(500),
    answer: Duration::from_millis(1_000),
};

/// The budget for a bridge that takes the connection and goes silent: the
/// release's connect, which a loopback connect never comes near, so only
/// the silent step can run out.
const CONNECTED: DialBudget = DialBudget {
    connect: CONNECT_TIMEOUT,
    answer: Duration::from_millis(1_000),
};

/// TEST-NET-1 (RFC 5737), which nothing routes: it takes no connection,
/// on a host whose default route drops it, as CI's and a person's do. A
/// host with no route at all refuses it at once, which fails these cases
/// as the environment, not as a regression.
const BLACKHOLE: &str = "192.0.2.1:9";

/// A loopback port that takes every connection and answers nothing, as a
/// bridge behind a firewall that drops what reaches it looks: its
/// address, until the test ends.
async fn silent_bridge() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        let mut taken = Vec::new();
        loop {
            taken.push(listener.accept().await.unwrap().0);
        }
    });
    address
}

// Covers: each step of the link supervisor's dial gives up on a linked
// machine that never answers once its part of the budget passed, naming
// the step: the address check and each WebSocket stop at connecting to an
// address that takes no connection, and at the first answer or the
// WebSocket handshake on a bridge that takes the connection and goes
// silent; the link's hello stops at the hello. Without
// each bound, the dial waited for the OS, or forever.
// Owner: mesh::dial.
#[tokio::test]
async fn each_dial_step_stops_within_its_budget_on_a_silent_machine() {
    let silent = silent_bridge().await;
    let peer = DaemonId::new(PEER).unwrap();
    let url = |address: &str| -> BridgeUrl { format!("ws://{address}/ws").parse().unwrap() };
    let stalled = |failed: DialFailed| match failed {
        DialFailed::Stalled { at, stalled } => (
            at,
            stalled.stop,
            stalled.limit,
            stalled.waited >= stalled.limit,
        ),
        failed => panic!("{failed:?}"),
    };
    let check = |address: &str, budget: DialBudget| {
        let url = url(address);
        let peer = peer.clone();
        async move { check_machine(&url, &peer, budget).await.unwrap_err() }
    };
    let open = |address: &str, budget: DialBudget| {
        let url = url(address);
        async move {
            match dial(&url, Endpoint::Client, "token", budget).await {
                Ok(_) => panic!("{url} opened"),
                Err(failed) => failed,
            }
        }
    };
    let (_held, never_answers) = tokio::io::duplex(64);
    let mut parts = JoinSet::new();
    let hello = match handshake(never_answers, &peer, &mut parts, CONNECTED).await {
        Ok(_) => panic!("a silent stream answered the hello"),
        Err(failed) => failed,
    };
    let (connect, answer) = (UNREACHED.connect, CONNECTED.answer);
    assert_eq!(
        [
            stalled(check(BLACKHOLE, UNREACHED).await),
            stalled(check(&silent, CONNECTED).await),
            stalled(open(BLACKHOLE, UNREACHED).await),
            stalled(open(&silent, CONNECTED).await),
            stalled(hello),
        ],
        [
            (
                format!("its bridge at ws://{BLACKHOLE}/ws"),
                DialStop::Connect,
                connect,
                true
            ),
            (
                format!("its bridge at ws://{silent}/ws"),
                DialStop::FirstAnswer,
                answer,
                true
            ),
            (
                format!("ws://{BLACKHOLE}/ws"),
                DialStop::Connect,
                connect,
                true
            ),
            (
                format!("ws://{silent}/ws"),
                DialStop::Handshake,
                answer,
                true
            ),
            ("its daemon".to_owned(), DialStop::Hello, answer, true),
        ]
    );
}
