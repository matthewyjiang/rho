//! Asking the overlay network between a person's machines about it, through
//! its CLI: `tailscale status --json` or `netbird status --json`. The
//! bridge's setup reads this machine's address there
//! (`daemon_http::setup_overlay`), and the links read how their connections
//! cross it ([`Statuses::path_to`]). Each is best effort: an overlay that
//! isn't installed or doesn't answer says nothing.

use std::{collections::HashMap, net::IpAddr, time::Duration};

use rho_host_process::supervised_command::supervised_output;
use rho_protocol::LinkPath;
use serde::{Deserialize, Deserializer};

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

/// Where NetBird's CLI may be.
pub(crate) const NETBIRD_PROGRAMS: &[&str] = &["netbird"];

/// What `<program> status --json` prints; `None` when there is no such
/// program.
pub(crate) async fn status_json(program: &str) -> Result<Option<Vec<u8>>, String> {
    let mut command = tokio::process::Command::new(program);
    // Desktop launchers can omit even /usr/local/bin. Extend only the
    // probe's PATH, without starting a login shell on every link refresh.
    #[cfg(unix)]
    {
        use std::env;

        let mut path = env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
        let local = env::home_dir()
            .filter(|home| home.is_absolute())
            .map(|home| home.join(".local/bin"));
        if let Some(dir) = local.and_then(|dir| env::join_paths([dir]).ok()) {
            path.push(":");
            path.push(dir);
        }
        path.push(":/usr/local/bin:/usr/bin:/bin");
        #[cfg(target_os = "macos")]
        path.push(":/opt/homebrew/bin");
        #[cfg(target_os = "linux")]
        path.push(":/snap/bin");
        command.env("PATH", path);
    }
    command
        .args(["status", "--json"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(OVERLAY_TIMEOUT, supervised_output(&mut command)).await {
        Err(_) => {
            tracing::debug!(target: "rho_coding_agent::app::overlay", program, limit = ?OVERLAY_TIMEOUT, "timed out reading network status");
            Err("didn't answer; check that it's running".to_owned())
        }
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(Err(error)) => Err(format!("could not run `{program}`: {error}")),
        Ok(Ok(output)) if output.status.success() => Ok(Some(output.stdout)),
        Ok(Ok(output)) => Err(format!("`{program} status` failed with {}", output.status)),
    }
}

/// `tailscale status --json`, as far as rho reads it.
#[derive(Deserialize)]
pub(crate) struct TailscaleStatus {
    #[serde(rename = "BackendState")]
    pub(crate) backend_state: String,
    /// This machine.
    #[serde(rename = "Self")]
    pub(crate) this: Option<TailscalePeer>,
    #[serde(rename = "Peer", default, deserialize_with = "null_as_default")]
    peers: HashMap<String, TailscalePeer>,
}

#[derive(Deserialize)]
pub(crate) struct TailscalePeer {
    #[serde(rename = "DNSName", default)]
    pub(crate) dns_name: String,
    #[serde(rename = "TailscaleIPs", default, deserialize_with = "null_as_default")]
    pub(crate) tailscale_ips: Vec<IpAddr>,
    /// The peer's address when the two talk straight to each other.
    #[serde(rename = "CurAddr", default)]
    cur_addr: String,
    /// The peer's home relay region, set whether or not the two talk
    /// through it.
    #[serde(rename = "Relay", default)]
    relay: String,
}

/// `netbird status --json`, as far as rho reads it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NetbirdStatus {
    pub(crate) daemon_status: String,
    /// This machine's address, with its prefix length.
    #[serde(default)]
    pub(crate) netbird_ip: String,
    /// This machine's name.
    #[serde(default)]
    pub(crate) fqdn: String,
    #[serde(default, deserialize_with = "null_as_default")]
    peers: NetbirdPeers,
}

#[derive(Default, Deserialize)]
struct NetbirdPeers {
    #[serde(default, deserialize_with = "null_as_default")]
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

/// A collection Go's `encoding/json` may print as `null` when it is empty,
/// as Tailscale's `Peer` on a tailnet with no other machine.
fn null_as_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

/// What the overlays on this machine said of their peers, read once for
/// every link.
#[derive(Default)]
pub(crate) struct Statuses {
    tailscale: Option<TailscaleStatus>,
    netbird: Option<NetbirdStatus>,
}

impl Statuses {
    /// What each overlay installed here says now.
    pub(crate) async fn read() -> Self {
        Self {
            tailscale: first_status(tailscale_programs()).await,
            netbird: first_status(NETBIRD_PROGRAMS).await,
        }
    }

    /// Reads statuses as the CLIs printed them.
    #[cfg(test)]
    fn of(tailscale: Option<&str>, netbird: Option<&str>) -> Self {
        Self {
            tailscale: tailscale.and_then(|json| serde_json::from_str(json).ok()),
            netbird: netbird.and_then(|json| serde_json::from_str(json).ok()),
        }
    }

    /// How this machine's connection to the overlay peer at `host`, an
    /// address or a name there, crosses the network, as Tailscale, then
    /// NetBird, says; `None` when neither knows it.
    ///
    /// A host that is an address or a full name is looked for in both
    /// before a bare first label is, so a machine on both overlays under
    /// one name reads as the overlay its bridge's host is on.
    pub(crate) fn path_to(&self, host: &str) -> Option<LinkPath> {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        [Naming::Exactly, Naming::ByFirstLabel]
            .into_iter()
            .find_map(|naming| {
                self.tailscale
                    .as_ref()
                    .and_then(|status| tailscale_path(status, host, naming))
                    .or_else(|| {
                        self.netbird
                            .as_ref()
                            .and_then(|status| netbird_path(status, host, naming))
                    })
            })
    }
}

/// The status the first of `programs` that is installed prints, if it
/// reads.
async fn first_status<T: serde::de::DeserializeOwned>(programs: &[&str]) -> Option<T> {
    for program in programs {
        if let Ok(Some(json)) = status_json(program).await {
            return serde_json::from_slice(&json).ok();
        }
    }
    None
}

/// How a host may name an overlay peer.
#[derive(Clone, Copy)]
enum Naming {
    /// By one of its addresses, or its full name.
    Exactly,
    /// By its name's first label, which the overlay's DNS search domain
    /// resolves too.
    ByFirstLabel,
}

/// Whether `host` names, as `naming` lets it, an overlay peer with
/// addresses `ips` and name `fqdn`.
fn names(host: &str, ips: &[IpAddr], fqdn: &str, naming: Naming) -> bool {
    let fqdn = fqdn.trim_end_matches('.');
    let host = host.trim_end_matches('.');
    if fqdn.is_empty() && host.parse::<IpAddr>().is_err() {
        return false;
    }
    match naming {
        Naming::Exactly => host
            .parse::<IpAddr>()
            .map_or_else(|_| fqdn.eq_ignore_ascii_case(host), |ip| ips.contains(&ip)),
        Naming::ByFirstLabel => fqdn
            .split_once('.')
            .is_some_and(|(short, _)| short.eq_ignore_ascii_case(host)),
    }
}

/// The peer at `host` in Tailscale's status: direct when Tailscale knows
/// its address, relayed when the two only talk through its relay.
fn tailscale_path(status: &TailscaleStatus, host: &str, naming: Naming) -> Option<LinkPath> {
    let peer = status
        .peers
        .values()
        .find(|peer| names(host, &peer.tailscale_ips, &peer.dns_name, naming))?;
    if !peer.cur_addr.is_empty() {
        Some(LinkPath::Direct)
    } else if !peer.relay.is_empty() {
        Some(LinkPath::Relayed)
    } else {
        None
    }
}

/// The peer at `host` in NetBird's status, as its connection type says.
fn netbird_path(status: &NetbirdStatus, host: &str, naming: Naming) -> Option<LinkPath> {
    let peer = status.peers.details.iter().find(|peer| {
        let ip = peer.netbird_ip.split('/').next().unwrap_or_default();
        let ips: Vec<IpAddr> = ip.parse().into_iter().collect();
        names(host, &ips, &peer.fqdn, naming)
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
