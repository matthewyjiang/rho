use pretty_assertions::assert_eq;
use rho_protocol::BridgeUrl;

use super::{websocket_beside, PEER_ENDPOINT};

// Covers: a linked machine's `/peer` is dialed beside its bridge's
// WebSocket, over TLS exactly when the bridge's address is `wss://`, and
// under the same path prefix as a bridge behind a proxy.
// Owner: daemon_http::peer.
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
