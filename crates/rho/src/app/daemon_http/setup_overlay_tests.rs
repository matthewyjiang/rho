use std::net::Ipv4Addr;

use pretty_assertions::assert_eq;

use super::{parse_netbird, parse_tailscale, Overlay};

// Covers: this machine's overlay address and name are read from what
// `tailscale status --json` and `netbird status --json` print, and an
// overlay that is not up yields none, even when it prints its empty peer
// list as `null`, as Go does on a tailnet with no other machine.
// Owner: bridge setup overlay discovery (pure).
#[test]
fn the_overlay_address_is_read_from_its_status() {
    let tailscale = |state: &str| {
        serde_json::json!({
            "BackendState": state,
            "Self": {
                "HostName": "devbox",
                "DNSName": "devbox.tail1234.ts.net.",
                "TailscaleIPs": ["fd7a:115c:a1e0::1", "100.101.102.103"],
            },
            "Peer": null,
        })
        .to_string()
    };
    // As NetBird 0.x printed it here, trimmed to the fields setup reads.
    let netbird = |state: &str| {
        serde_json::json!({
            "daemonStatus": state,
            "netbirdIp": "100.75.54.239/16",
            "fqdn": "workstation.netbird.jianglabs",
            "peers": {"total": 0, "details": null},
        })
        .to_string()
    };
    assert_eq!(
        [
            parse_tailscale(tailscale("Running").as_bytes()),
            parse_tailscale(tailscale("NeedsLogin").as_bytes()),
            parse_netbird(netbird("Connected").as_bytes()),
            parse_netbird(netbird("NeedsLogin").as_bytes()),
        ],
        [
            Ok(Overlay {
                ip: Ipv4Addr::new(100, 101, 102, 103),
                fqdn: Some("devbox.tail1234.ts.net".to_owned()),
            }),
            Err("state NeedsLogin".to_owned()),
            Ok(Overlay {
                ip: Ipv4Addr::new(100, 75, 54, 239),
                fqdn: Some("workstation.netbird.jianglabs".to_owned()),
            }),
            Err("state NeedsLogin".to_owned()),
        ]
    );
}
