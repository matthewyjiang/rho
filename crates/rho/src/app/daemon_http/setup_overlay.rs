//! Finding this machine on an encrypted overlay network, for the address
//! `rho daemon bridge setup` gives the bridge: Tailscale, then NetBird, as
//! each one's CLI reports it.

use std::net::{IpAddr, Ipv4Addr};

use crate::app::overlay::{
    status_json, tailscale_programs, NetbirdStatus, TailscaleStatus, NETBIRD_PROGRAMS,
};

/// This machine on an overlay network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Overlay {
    pub(crate) ip: Ipv4Addr,
    /// Its name there, such as `devbox.tail1234.ts.net`.
    pub(crate) fqdn: Option<String>,
}

impl Overlay {
    /// Its names there: the full one, then its first label, which the
    /// overlay's DNS search domain resolves too (MagicDNS's `devbox`).
    pub(super) fn names(&self) -> Vec<String> {
        let Some(fqdn) = &self.fqdn else {
            return Vec::new();
        };
        let mut names = vec![fqdn.clone()];
        if let Some((short, _)) = fqdn.split_once('.') {
            names.push(short.to_owned());
        }
        names
    }
}

/// This machine on Tailscale, from `tailscale status --json`.
pub(super) fn parse_tailscale(json: &[u8]) -> Result<Overlay, String> {
    let status: TailscaleStatus =
        serde_json::from_slice(json).map_err(|error| format!("unreadable status: {error}"))?;
    if status.backend_state != "Running" {
        return Err(format!("state {}", status.backend_state));
    }
    let this = status.this.ok_or("no address")?;
    let ip = this
        .tailscale_ips
        .iter()
        .find_map(|ip| match ip {
            IpAddr::V4(ip) => Some(*ip),
            IpAddr::V6(_) => None,
        })
        .ok_or("no IPv4 address")?;
    let fqdn = this.dns_name.trim_end_matches('.');
    Ok(Overlay {
        ip,
        fqdn: (!fqdn.is_empty()).then(|| fqdn.to_owned()),
    })
}

/// This machine on NetBird, from `netbird status --json`.
pub(super) fn parse_netbird(json: &[u8]) -> Result<Overlay, String> {
    let status: NetbirdStatus =
        serde_json::from_slice(json).map_err(|error| format!("unreadable status: {error}"))?;
    if status.daemon_status != "Connected" {
        return Err(format!("state {}", status.daemon_status));
    }
    let address = status.netbird_ip.split('/').next().unwrap_or_default();
    let ip = address
        .parse()
        .map_err(|_| format!("no IPv4 address in {:?}", status.netbird_ip))?;
    Ok(Overlay {
        ip,
        fqdn: (!status.fqdn.is_empty()).then_some(status.fqdn),
    })
}

/// Reads an overlay CLI's `status --json`.
type ParseStatus = fn(&[u8]) -> Result<Overlay, String>;

/// Asks Tailscale, then NetBird, for this machine's overlay address. The
/// error names what each said.
pub(crate) async fn find_overlay() -> Result<Overlay, String> {
    let overlays: [(&str, &[&str], ParseStatus); 2] = [
        ("Tailscale", tailscale_programs(), parse_tailscale),
        ("NetBird", NETBIRD_PROGRAMS, parse_netbird),
    ];
    let mut why = Vec::new();
    for (name, programs, parse) in overlays {
        let mut said = "CLI not found; check PATH".to_owned();
        for program in programs {
            match status_json(program).await {
                Ok(Some(json)) => match parse(&json) {
                    Ok(overlay) => return Ok(overlay),
                    Err(error) => said = error,
                },
                Ok(None) => {}
                Err(error) => said = error,
            }
        }
        why.push(format!("{name}: {said}"));
    }
    Err(why.join("; "))
}

#[cfg(test)]
#[path = "setup_overlay_tests.rs"]
mod tests;
