//! Reading Windows Firewall's state, which needs no admin: what
//! [`READ_SCRIPT`] prints, and [`parse`], which turns it into the typed
//! [`Reading`] the decision in `super` reads.

use std::{
    net::{IpAddr, Ipv4Addr},
    ops::RangeInclusive,
    path::PathBuf,
};

use anyhow::Context as _;
use serde::Deserialize;

use super::{Action, Firewall, Network, OnProfile, Ports, Profile, Reading, Remote, Rule};

/// What prints the firewall's state as JSON, for [`parse`], as [`script`]
/// runs it: whether Group Policy overrides local rules, the profiles in the order Domain,
/// Private, Public, the networks this machine is on with their addresses,
/// the path of the process `$bridgePid` names, and every enabled inbound
/// rule.
// Only `script`, which is Windows-only, uses it, but doc links elsewhere
// name it on every OS.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) const READ_SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$WarningPreference = 'SilentlyContinue'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
$policy = New-Object -ComObject HNetCfg.FwPolicy2
$profiles = foreach ($type in 1, 2, 4) {
    @{ type = $type; enabled = $policy.FirewallEnabled($type); block_all = $policy.BlockAllInboundTraffic($type); default_inbound = $policy.DefaultInboundAction($type) }
}
$addresses = @{}
foreach ($adapter in [System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces()) {
    $ip = $adapter.GetIPProperties()
    $unicast = @($ip.UnicastAddresses | ForEach-Object { $_.Address.ToString() })
    foreach ($family in 'GetIPv4Properties', 'GetIPv6Properties') {
        $index = try { $ip.$family().Index } catch { $null }
        if ($index) { $addresses[[int]$index] += $unicast }
    }
}
$networks = foreach ($connection in Get-CimInstance -Namespace root/StandardCimv2 -ClassName MSFT_NetConnectionProfile) {
    @{ category = [int]$connection.NetworkCategory; addresses = @($addresses[[int]$connection.InterfaceIndex] | Select-Object -Unique) }
}
$bridge = if ($bridgePid) { Get-Process -Id $bridgePid -ErrorAction SilentlyContinue }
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
ConvertTo-Json -Compress -Depth 4 -InputObject @{ modify_state = $policy.LocalPolicyModifyState; profiles = @($profiles); networks = @($networks); bridge_program = $bridge.Path; rules = @($rules) }
"#;

/// [`READ_SCRIPT`], reading the program of the bridge process `bridge_pid`
/// too, when there is one.
#[cfg(windows)]
pub(super) fn script(bridge_pid: Option<u32>) -> String {
    format!("$bridgePid = {}\n{READ_SCRIPT}", bridge_pid.unwrap_or(0))
}

/// What [`READ_SCRIPT`] printed; an error when it is not what was
/// measured.
pub(super) fn parse(output: &str) -> anyhow::Result<Reading> {
    let reading: Printed =
        serde_json::from_str(output.trim()).context("unrecognized firewall state")?;
    match reading.modify_state {
        // `NET_FW_MODIFY_STATE_OK`, and `_INBOUND_BLOCKED`: "block all" on
        // for a current profile, which `block_all` reads per profile.
        0 | 2 => {}
        // `_GP_OVERRIDE`.
        1 => return Ok(Reading::ManagedByPolicy),
        other => anyhow::bail!("unrecognized modify state {other}"),
    }
    let mut on = Vec::new();
    for profile in reading.profiles {
        let blocks_unlisted = match profile.default_inbound {
            0 => true,
            1 => false,
            other => anyhow::bail!("unrecognized default inbound action {other}"),
        };
        let kind = Profile::of_bit(profile.kind)
            .with_context(|| format!("unrecognized profile {}", profile.kind))?;
        if profile.enabled {
            on.push(OnProfile {
                profile: kind,
                blocks_unlisted,
                blocks_all: profile.block_all,
            });
        }
    }
    let networks = reading
        .networks
        .into_iter()
        .map(|network| {
            Ok(Network {
                // `MSFT_NetConnectionProfile.NetworkCategory`.
                profile: match network.category {
                    0 => Profile::Public,
                    1 => Profile::Private,
                    2 => Profile::Domain,
                    other => anyhow::bail!("unrecognized network category {other}"),
                },
                // A link-local address with its zone, as `fe80::1%12`, never
                // is the bridge's.
                addresses: network
                    .addresses
                    .iter()
                    .filter_map(|address| address.parse().ok())
                    .collect(),
            })
        })
        .collect::<anyhow::Result<_>>()?;
    let rules = reading
        .rules
        .into_iter()
        .map(ReadRule::parse)
        .collect::<anyhow::Result<_>>()?;
    Ok(Reading::Local(Firewall {
        on,
        rules,
        networks,
        bridge_program: reading.bridge_program.map(PathBuf::from),
    }))
}

/// What [`READ_SCRIPT`] prints.
#[derive(Deserialize)]
struct Printed {
    /// `NET_FW_MODIFY_STATE`.
    modify_state: u32,
    profiles: Vec<ReadProfile>,
    networks: Vec<ReadNetwork>,
    bridge_program: Option<String>,
    rules: Vec<ReadRule>,
}

#[derive(Deserialize)]
struct ReadNetwork {
    /// `MSFT_NetConnectionProfile.NetworkCategory`: 0 public, 1 private,
    /// 2 domain.
    category: u32,
    /// Its adapter's addresses.
    addresses: Vec<String>,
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
    fn parse(self) -> anyhow::Result<Rule> {
        let action = match self.action {
            0 => Action::Block,
            1 => Action::Allow,
            other => anyhow::bail!("unrecognized rule action {other}"),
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
        Ok(Rule {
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
    let (mut ranges, mut unknown) = (Vec::new(), false);
    for entry in addresses.split(',') {
        match address_range(entry.trim()) {
            Some(range) => ranges.push(range),
            None => unknown = true,
        }
    }
    Remote::Only { ranges, unknown }
}

/// The addresses one entry of a rule's remote addresses names; none for a
/// keyword, or an entry not parsed.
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
    // A whole-width prefix shifts every bit out, which `>>` would refuse.
    Some(all & !all.checked_shr(prefix).unwrap_or(0))
}
