use pretty_assertions::assert_eq;
use rho_protocol::LinkPath;

use super::{netbird_path, tailscale_path};

/// `tailscale status --json`, cut to what a path reads: one peer it reaches
/// directly, one only through a relay, one it knows nothing of yet.
const TAILSCALE: &str = r#"{
  "BackendState": "Running",
  "Peer": {
    "nodekey:aa": {
      "DNSName": "mac.tail1234.ts.net.",
      "TailscaleIPs": ["100.101.102.103", "fd7a:115c:a1e0::1"],
      "CurAddr": "192.168.1.20:41641",
      "Relay": "nyc"
    },
    "nodekey:bb": {
      "DNSName": "lab.tail1234.ts.net.",
      "TailscaleIPs": ["100.101.102.104"],
      "CurAddr": "",
      "Relay": "sfo"
    },
    "nodekey:cc": {
      "DNSName": "vps.tail1234.ts.net.",
      "TailscaleIPs": ["100.101.102.105"],
      "CurAddr": "",
      "Relay": ""
    }
  }
}"#;

/// `netbird status --json`, cut likewise, as NetBird 0.4x prints it.
const NETBIRD: &str = r#"{
  "daemonStatus": "Connected",
  "peers": {
    "total": 3,
    "connected": 2,
    "details": [
      {"fqdn": "node0.netbird.cloud", "netbirdIp": "100.75.19.168", "status": "Connected", "connectionType": "P2P"},
      {"fqdn": "mac.netbird.cloud", "netbirdIp": "100.75.20.7", "status": "Connected", "connectionType": "Relayed"},
      {"fqdn": "win.netbird.cloud", "netbirdIp": "100.75.31.73", "status": "Connecting", "connectionType": "-"}
    ]
  }
}"#;

// Covers: a link's path reads as direct when the overlay talks straight to
// the peer its bridge's host names, by address, full name or first label,
// and relayed when it goes through a relay; a peer the overlay hasn't
// connected, one it doesn't list, or an answer it can't read says nothing.
// Owner: mesh::overlay.
#[test]
fn a_links_path_is_what_the_overlay_says_of_its_bridges_host() {
    let cases = [
        (TAILSCALE, "100.101.102.103", Some(LinkPath::Direct)),
        (TAILSCALE, "mac.tail1234.ts.net", Some(LinkPath::Direct)),
        (TAILSCALE, "lab", Some(LinkPath::Relayed)),
        (TAILSCALE, "fd7a:115c:a1e0::1", Some(LinkPath::Direct)),
        (TAILSCALE, "vps", None),
        (TAILSCALE, "100.64.0.9", None),
        (NETBIRD, "100.75.19.168", Some(LinkPath::Direct)),
        (NETBIRD, "mac.netbird.cloud", Some(LinkPath::Relayed)),
        (NETBIRD, "win", None),
        (NETBIRD, "node0.example.com", None),
        ("not json", "mac", None),
    ];
    for (json, host, expected) in cases {
        let read = if json == NETBIRD {
            netbird_path(json.as_bytes(), host)
        } else {
            tailscale_path(json.as_bytes(), host)
        };
        assert_eq!(read, expected, "{host}");
    }
}
