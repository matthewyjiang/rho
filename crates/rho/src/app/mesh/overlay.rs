//! Asking the overlay network between machines about it, through its CLI:
//! `tailscale status --json` or `netbird status --json`. The bridge's setup
//! reads this machine's address there (`daemon_http::setup_overlay`), and
//! the links read how their connections cross it ([`path_to`]). Each is
//! best effort: an overlay that isn't installed or doesn't answer says
//! nothing.

use std::{net::IpAddr, time::Duration};

use rho_protocol::LinkPath;
use serde::Deserialize;

/// How long an overlay's CLI may take to report.
//
// Tripwire. Measured on Linux with NetBird connected, 7 runs: `netbird
// status --json` took 0.03 s with no terminal on stdin, as setup runs it,
// and up to 1.34 s with one. Ten seconds is a CLI that is wedged.
const OVERLAY_TIMEOUT: Duration = Duration::from_secs(10);

/// Where Tailscale's CLI may be, in the order tried.
pub(crate) fn tailscale_programs() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        // The App Store app puts no `tailscale` on the PATH.
        &[
            "tailscale",
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        ]
    } else {
        &["tailscale"]
    }
}

/// What `<program> status --json` prints; `None` when there is no such
/// program.
pub(crate) async fn status_json(program: &str) -> Result<Option<Vec<u8>>, String> {
    let child = tokio::process::Command::new(program)
        .args(["status", "--json"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(OVERLAY_TIMEOUT, child).await {
        Err(_) => Err(format!(
            "`{program} status --json` did not answer within OVERLAY_TIMEOUT ({OVERLAY_TIMEOUT:?})"
        )),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(Err(error)) => Err(format!("could not run `{program}`: {error}")),
        Ok(Ok(output)) if output.status.success() => Ok(Some(output.stdout)),
        Ok(Ok(output)) => Err(format!("`{program} status` failed with {}", output.status)),
    }
}

/// How this machine's connection to the overlay peer at `host`, an address
/// or a name there, crosses the network, as Tailscale, then NetBird, says;
/// `None` when neither knows it.
pub(super) async fn path_to(host: &str) -> Option<LinkPath> {
    let overlays: [(&[&str], ReadPath); 2] = [
        (tailscale_programs(), tailscale_path),
        (&["netbird"], netbird_path),
    ];
    for (programs, read) in overlays {
        for program in programs {
            if let Ok(Some(json)) = status_json(program).await {
                if let Some(path) = read(&json, host) {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Reads how the peer at a host crosses the network from an overlay's
/// `status --json`.
type ReadPath = fn(&[u8], &str) -> Option<LinkPath>;

/// Whether `host` names an overlay peer with address `ips` and name `fqdn`:
/// either, or the name's first label, which the overlay's DNS search domain
/// resolves too.
fn names(host: &str, ips: &[IpAddr], fqdn: &str) -> bool {
    let fqdn = fqdn.trim_end_matches('.');
    let host = host.trim_end_matches('.');
    match host.parse::<IpAddr>() {
        Ok(ip) => ips.contains(&ip),
        Err(_) => {
            !fqdn.is_empty()
                && (fqdn.eq_ignore_ascii_case(host)
                    || fqdn
                        .split_once('.')
                        .is_some_and(|(short, _)| short.eq_ignore_ascii_case(host)))
        }
    }
}

/// `tailscale status --json`, as far as a path reads it.
#[derive(Deserialize)]
struct TailscaleStatus {
    #[serde(rename = "Peer", default)]
    peers: std::collections::HashMap<String, TailscalePeer>,
}

#[derive(Deserialize)]
struct TailscalePeer {
    #[serde(rename = "DNSName", default)]
    dns_name: String,
    #[serde(rename = "TailscaleIPs", default)]
    tailscale_ips: Vec<IpAddr>,
    /// The peer's address when the two talk straight to each other.
    #[serde(rename = "CurAddr", default)]
    cur_addr: String,
    /// The relay region the two talk through when they don't.
    #[serde(rename = "Relay", default)]
    relay: String,
}

/// The peer at `host` in Tailscale's `status --json`: direct when Tailscale
/// knows its address, relayed when it only knows its relay.
fn tailscale_path(json: &[u8], host: &str) -> Option<LinkPath> {
    let status: TailscaleStatus = serde_json::from_slice(json).ok()?;
    let peer = status
        .peers
        .values()
        .find(|peer| names(host, &peer.tailscale_ips, &peer.dns_name))?;
    if !peer.cur_addr.is_empty() {
        Some(LinkPath::Direct)
    } else if !peer.relay.is_empty() {
        Some(LinkPath::Relayed)
    } else {
        None
    }
}

/// `netbird status --json`, as far as a path reads it.
#[derive(Deserialize)]
struct NetbirdStatus {
    #[serde(default)]
    peers: NetbirdPeers,
}

#[derive(Default, Deserialize)]
struct NetbirdPeers {
    #[serde(default)]
    details: Vec<NetbirdPeer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NetbirdPeer {
    #[serde(default)]
    fqdn: String,
    #[serde(default)]
    netbird_ip: String,
    /// `P2P`, `Relayed`, or `-` while not connected.
    #[serde(default)]
    connection_type: String,
}

/// The peer at `host` in NetBird's `status --json`, as its connection type
/// says.
fn netbird_path(json: &[u8], host: &str) -> Option<LinkPath> {
    let status: NetbirdStatus = serde_json::from_slice(json).ok()?;
    let peer = status.peers.details.iter().find(|peer| {
        let ip = peer.netbird_ip.split('/').next().unwrap_or_default();
        let ips: Vec<IpAddr> = ip.parse().into_iter().collect();
        names(host, &ips, &peer.fqdn)
    })?;
    match peer.connection_type.as_str() {
        "P2P" => Some(LinkPath::Direct),
        "Relayed" => Some(LinkPath::Relayed),
        _ => None,
    }
}

#[cfg(test)]
#[path = "overlay_tests.rs"]
mod tests;
