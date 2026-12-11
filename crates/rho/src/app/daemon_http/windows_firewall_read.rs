//! Reading Windows Firewall's state, which needs no admin: what
//! [`READ_SCRIPT`] prints, and [`parse`], which turns it into the typed
//! [`Firewall`] the decision in `super` reads.

use std::{
    net::{IpAddr, Ipv4Addr},
    ops::RangeInclusive,
    path::PathBuf,
};

use serde::Deserialize;

use super::{Action, Firewall, OnProfile, Ports, Profile, Remote, Rule};

/// What prints the firewall's state as JSON, for [`parse`]: the profiles in
/// the order Domain, Private, Public, and every enabled inbound rule.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) const READ_SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
$policy = New-Object -ComObject HNetCfg.FwPolicy2
$profiles = foreach ($type in 1, 2, 4) {
    @{ type = $type; enabled = $policy.FirewallEnabled($type); block_all = $policy.BlockAllInboundTraffic($type); default_inbound = $policy.DefaultInboundAction($type) }
}
$rules = foreach ($rule in $policy.Rules) {
    if ($rule.Enabled -and $rule.Direction -eq 1) {
        @{
            action = $rule.Action; protocol = $rule.Protocol; local_ports = $rule.LocalPorts; remote_addresses = $rule.RemoteAddresses
            profiles = $rule.Profiles; program = $rule.ApplicationName; service = $rule.ServiceName; package = $rule.LocalAppPackageId
            local_addresses = $rule.LocalAddresses; interface_types = $rule.InterfaceTypes; interfaces = [bool]$rule.Interfaces
            user_owner = $rule.LocalUserOwner; local_users = $rule.LocalUserAuthorizedList; remote_users = $rule.RemoteUserAuthorizedList; remote_machines = $rule.RemoteMachineAuthorizedList
        }
    }
}
ConvertTo-Json -Compress -Depth 3 -InputObject @{ profiles = @($profiles); rules = @($rules) }
"#;

/// The firewall [`READ_SCRIPT`] printed; none when what it printed is not
/// what was measured.
pub(super) fn parse(output: &str) -> Option<Firewall> {
    let reading: Reading = serde_json::from_str(output.trim()).ok()?;
    let mut on = Vec::new();
    for profile in reading.profiles {
        let blocks_unlisted = match profile.default_inbound {
            0 => true,
            1 => false,
            _ => return None,
        };
        let kind = Profile::of_bit(profile.kind)?;
        if profile.enabled {
            on.push(OnProfile {
                profile: kind,
                blocks_unlisted,
                blocks_all: profile.block_all,
            });
        }
    }
    let rules = reading
        .rules
        .into_iter()
        .map(ReadRule::parse)
        .collect::<Option<_>>()?;
    Some(Firewall { on, rules })
}

/// What [`READ_SCRIPT`] prints.
#[derive(Deserialize)]
struct Reading {
    profiles: Vec<ReadProfile>,
    rules: Vec<ReadRule>,
}

#[derive(Deserialize)]
struct ReadProfile {
    #[serde(rename = "type")]
    kind: u32,
    enabled: bool,
    block_all: bool,
    /// `NET_FW_ACTION`: 0 block, 1 allow.
    default_inbound: u32,
}

#[derive(Deserialize)]
struct ReadRule {
    /// `NET_FW_ACTION`: 0 block, 1 allow.
    action: u32,
    /// An IANA protocol number, or 256 for any.
    protocol: u32,
    /// None for a protocol without ports.
    local_ports: Option<String>,
    remote_addresses: Option<String>,
    profiles: u32,
    program: Option<String>,
    service: Option<String>,
    package: Option<String>,
    local_addresses: Option<String>,
    interface_types: Option<String>,
    interfaces: bool,
    user_owner: Option<String>,
    local_users: Option<String>,
    remote_users: Option<String>,
    remote_machines: Option<String>,
}

impl ReadRule {
    fn parse(self) -> Option<Rule> {
        let action = match self.action {
            0 => Action::Block,
            1 => Action::Allow,
            _ => return None,
        };
        let set = |field: &Option<String>| field.as_deref().is_some_and(|value| !value.is_empty());
        let narrowed = set(&self.service)
            || set(&self.package)
            || set(&self.user_owner)
            || set(&self.local_users)
            || set(&self.remote_users)
            || set(&self.remote_machines)
            || self.interfaces
            || self
                .local_addresses
                .as_deref()
                .is_some_and(|addresses| addresses != "*")
            || self
                .interface_types
                .as_deref()
                .is_some_and(|types| types != "All");
        Some(Rule {
            action,
            profiles: self.profiles,
            tcp: matches!(self.protocol, TCP | ANY_PROTOCOL),
            ports: parse_ports(self.local_ports.as_deref().unwrap_or("*")),
            remote: parse_remote(self.remote_addresses.as_deref().unwrap_or("*")),
            program: self.program.map(PathBuf::from),
            narrowed,
        })
    }
}

const TCP: u32 = 6;
const ANY_PROTOCOL: u32 = 256;

/// Local ports as a rule lists them: `*`, or a comma-separated list of
/// ports, ranges such as `5000-5020`, and keywords.
fn parse_ports(ports: &str) -> Ports {
    if ports.trim() == "*" {
        return Ports::Any;
    }
    let only = ports
        .split(',')
        .filter_map(|entry| {
            let entry = entry.trim();
            let (low, high) = entry.split_once('-').unwrap_or((entry, entry));
            Some(low.parse().ok()?..=high.parse().ok()?)
        })
        .collect();
    Ports::Only(only)
}

/// Remote addresses as a rule lists them: `*`, or a comma-separated list of
/// addresses, subnets as `address/mask` or `address/prefix`, ranges as
/// `low-high`, and keywords.
fn parse_remote(addresses: &str) -> Remote {
    if addresses.trim() == "*" {
        return Remote::Any;
    }
    let mut local_subnet = false;
    let mut ranges = Vec::new();
    for entry in addresses.split(',').map(str::trim) {
        if entry.eq_ignore_ascii_case("LocalSubnet") {
            local_subnet = true;
        } else if let Some(range) = address_range(entry) {
            ranges.push(range);
        }
    }
    Remote::Only {
        local_subnet,
        ranges,
    }
}

/// The addresses one entry of a rule's remote addresses names; none for a
/// keyword.
fn address_range(entry: &str) -> Option<RangeInclusive<IpAddr>> {
    if let Some((low, high)) = entry.split_once('-') {
        return Some(low.parse().ok()?..=high.parse().ok()?);
    }
    let Some((address, mask)) = entry.split_once('/') else {
        let address = entry.parse().ok()?;
        return Some(address..=address);
    };
    match address.parse().ok()? {
        IpAddr::V4(address) => {
            let mask = match mask.parse::<Ipv4Addr>() {
                Ok(mask) => u32::from(mask),
                Err(_) => u32::try_from(prefix_mask(mask.parse().ok()?, 32)?).ok()?,
            };
            let low = u32::from(address) & mask;
            Some(IpAddr::from(Ipv4Addr::from(low))..=IpAddr::from(Ipv4Addr::from(low | !mask)))
        }
        IpAddr::V6(address) => {
            let mask = prefix_mask(mask.parse().ok()?, 128)?;
            let low = u128::from(address) & mask;
            Some(IpAddr::from(low.to_be_bytes())..=IpAddr::from((low | !mask).to_be_bytes()))
        }
    }
}

/// The mask of a `prefix`-bit network in a `width`-bit address, in the
/// address's low bits.
fn prefix_mask(prefix: u32, width: u32) -> Option<u128> {
    if prefix > width {
        return None;
    }
    let all = u128::MAX >> (128 - width);
    Some(all & !(all >> prefix))
}
