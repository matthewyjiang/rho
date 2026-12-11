//! Whether Windows Firewall lets other machines reach the bridge, read as a
//! person without admin may, so `rho daemon bridge setup` and
//! `rho/mesh/listen` can say what to run in an elevated PowerShell when it
//! does not (`docs/bridge.md`, "Windows Firewall"). Rho never changes the
//! firewall: adding or removing a rule needs elevation, reading them does
//! not.
//!
//! Windows asks the first time a program listens with no rule allowing it.
//! An admin who declines, or any standard user, leaves block rules for that
//! program, and a block rule beats every allow rule. With notifications off
//! nothing is asked and the profile's default, block, applies. Either way
//! the connection is dropped before it is taken, so a blocked bridge looks
//! like a machine that is off.
//!
//! What it reads is the COM `HNetCfg.FwPolicy2`, through Windows PowerShell,
//! as [`read::READ_SCRIPT`] prints it. What the parser reads, and what it
//! concludes, is what Windows Server 2025 and Windows 11 printed on GitHub's
//! runners, as admin and as a standard user (the receipt is in the pull
//! request that added this module):
//! - per profile (domain, private, public), whether the firewall is on,
//!   whether it blocks a connection no rule names (`DefaultInboundAction`),
//!   and whether it blocks every connection, allowed or not
//!   (`BlockAllInboundTraffic`, Windows Security's "Blocks all incoming
//!   connections, including those in the list of allowed apps");
//! - every enabled inbound rule's action, protocol, local ports, remote
//!   addresses, profiles and program, and whether it is also limited to a
//!   service, an app package, a user, an interface or a local address,
//!   which this doesn't follow: such an allow rule never counts for the
//!   bridge. Store apps' rules allow any port with no program, limited by
//!   their owner.
//! - A connection to a loopback address is never filtered, so a bridge on
//!   loopback, behind a proxy, is never warned about.

use std::{
    net::{IpAddr, SocketAddr},
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

#[path = "windows_firewall_read.rs"]
mod read;

/// The network profiles Windows Firewall keeps a setting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Profile {
    Domain,
    Private,
    Public,
}

impl Profile {
    /// Its bit in `NET_FW_PROFILE_TYPE2`, as a rule's `Profiles` holds it.
    fn bit(self) -> u32 {
        match self {
            Self::Domain => 1,
            Self::Private => 2,
            Self::Public => 4,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Domain => "Domain",
            Self::Private => "Private",
            Self::Public => "Public",
        }
    }

    fn of_bit(bit: u32) -> Option<Self> {
        [Self::Domain, Self::Private, Self::Public]
            .into_iter()
            .find(|profile| profile.bit() == bit)
    }
}

/// A profile the firewall is on for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OnProfile {
    profile: Profile,
    /// It blocks a connection no rule allows; off, only block rules block.
    blocks_unlisted: bool,
    /// It blocks every connection, whatever its rules allow.
    blocks_all: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Allow,
    Block,
}

/// The local ports a rule covers.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ports {
    Any,
    /// Only these; a keyword such as `RPC` names ports the bridge's never
    /// is, and is left out.
    Only(Vec<RangeInclusive<u16>>),
}

/// The remote addresses a rule covers.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Remote {
    Any,
    /// Only these; keywords other than `LocalSubnet`, such as `Internet`,
    /// are left out.
    Only {
        local_subnet: bool,
        ranges: Vec<RangeInclusive<IpAddr>>,
    },
}

/// An enabled inbound rule.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    action: Action,
    /// The profiles it applies in, as `NET_FW_PROFILE_TYPE2` bits.
    profiles: u32,
    /// It covers TCP: its protocol is TCP or any.
    tcp: bool,
    ports: Ports,
    remote: Remote,
    /// The only program it applies to; none for every program.
    program: Option<PathBuf>,
    /// It is also limited to a service, an app package, a user, an
    /// interface or a local address.
    narrowed: bool,
}

/// What the firewall does, as [`read::READ_SCRIPT`] read it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Firewall {
    /// The profiles it is on for; it lets everything through the others.
    on: Vec<OnProfile>,
    rules: Vec<Rule>,
}

impl Ports {
    fn covers(&self, port: u16) -> bool {
        match self {
            Self::Any => true,
            Self::Only(ranges) => ranges.iter().any(|range| range.contains(&port)),
        }
    }
}

impl Remote {
    /// Whether it lets in the machines on this machine's network at `own`:
    /// any address, the local subnet, or a range holding `own`, as an
    /// overlay's machines share its range.
    fn covers_network_of(&self, own: IpAddr) -> bool {
        match self {
            Self::Any => true,
            Self::Only {
                local_subnet,
                ranges,
            } => *local_subnet || ranges.iter().any(|range| range.contains(&own)),
        }
    }
}

impl Rule {
    /// Whether it applies to TCP connections to `listen` in `profile`, from
    /// the machines on its network.
    fn covers(&self, profile: Profile, listen: SocketAddr) -> bool {
        self.profiles & profile.bit() != 0
            && self.tcp
            && self.ports.covers(listen.port())
            && self.remote.covers_network_of(listen.ip())
    }
}

/// Whether `program` is a rho, as the removal command in [`warning`]
/// matches it with PowerShell's `-like`, case-insensitively: `*\rho.exe`,
/// or `*\rho-*-*.exe`, the copy an update or Scoop runs the bridge from
/// (`daemon::executable_copy`).
fn names_rho(program: &Path) -> bool {
    let program = program.to_string_lossy().to_lowercase();
    let Some(stem) = program.strip_suffix(".exe") else {
        return false;
    };
    // The first `\rho-` leaves the most after it for `*-*`.
    stem.ends_with("\\rho")
        || stem
            .find("\\rho-")
            .is_some_and(|start| stem[start + "\\rho-".len()..].contains('-'))
}

/// What keeps other machines from the bridge, by profile, in the order
/// Domain, Private, Public; all empty when nothing does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Verdict {
    /// Profiles that block a connection no rule allows, with no rule
    /// allowing the bridge's: one for every program or a rho.
    unallowed: Vec<Profile>,
    /// Profiles with a block rule for a rho that covers the bridge.
    rho_blocked: Vec<Profile>,
    /// Profiles that block every connection.
    blocks_all: Vec<Profile>,
}

/// What `firewall` does with connections from other machines to the bridge
/// listening on `listen`. An allow rule for a program counts when it names
/// a rho, as [`names_rho`] does: which copy of rho serves changes with each
/// update, and the printed port rule is what lasts.
fn verdict(firewall: &Firewall, listen: SocketAddr) -> Verdict {
    let mut verdict = Verdict::default();
    if listen.ip().is_loopback() {
        return verdict;
    }
    for on in &firewall.on {
        let covering = firewall
            .rules
            .iter()
            .filter(|rule| rule.covers(on.profile, listen));
        let (mut allowed, mut rho_blocked) = (false, false);
        for rule in covering {
            match rule.action {
                Action::Allow => {
                    allowed |= !rule.narrowed && rule.program.as_deref().is_none_or(names_rho);
                }
                Action::Block => rho_blocked |= rule.program.as_deref().is_some_and(names_rho),
            }
        }
        if on.blocks_unlisted && !allowed {
            verdict.unallowed.push(on.profile);
        }
        if rho_blocked {
            verdict.rho_blocked.push(on.profile);
        }
        if on.blocks_all {
            verdict.blocks_all.push(on.profile);
        }
    }
    verdict
}

/// What to tell a person whose firewall does `verdict` to the bridge on
/// `listen`; none when it lets other machines in.
fn warning(verdict: &Verdict, listen: SocketAddr) -> Option<String> {
    let mut causes = Vec::new();
    let mut commands = Vec::new();
    if !verdict.unallowed.is_empty() {
        causes.push(format!(
            "no rule allows them in {}",
            profiles(&verdict.unallowed)
        ));
        commands.push(format!(
            "`New-NetFirewallRule -DisplayName \"rho bridge\" -Direction Inbound -Protocol TCP -LocalPort {} -RemoteAddress {} -Action Allow -Profile Any`, a rule for the port rather than for rho, whose path an update or Scoop's copy changes",
            listen.port(),
            remote_to_allow(listen.ip())
        ));
    }
    if !verdict.rho_blocked.is_empty() {
        causes.push(format!(
            "a block rule for rho, which declining Windows' prompt leaves, applies in {} and beats any allow rule",
            profiles(&verdict.rho_blocked)
        ));
        commands.push(format!(
            "`{REMOVE_RHO_BLOCK_RULES}`, which removes rho's block rules"
        ));
    }
    if !verdict.blocks_all.is_empty() {
        causes.push(format!(
            "in {}, it blocks all incoming connections, allowed ones included",
            profiles(&verdict.blocks_all)
        ));
        commands.push(format!(
            "`Set-NetFirewallProfile -Profile {} -AllowInboundRules True`",
            verdict
                .blocks_all
                .iter()
                .map(|profile| profile.name())
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    if causes.is_empty() {
        return None;
    }
    Some(format!(
        "Windows Firewall blocks incoming connections to the bridge on TCP {}: {}. Other machines can't dial in to this machine and devices can't pair with it, though it still links with machines it dials out to. To let them in, run in an elevated PowerShell {}",
        listen.port(),
        causes.join("; "),
        commands.join(", then ")
    ))
}

/// The command that removes every block rule whose program is a rho, as
/// [`names_rho`] follows it.
const REMOVE_RHO_BLOCK_RULES: &str = "Get-NetFirewallApplicationFilter | Where-Object { $_.Program -like '*\\rho.exe' -or $_.Program -like '*\\rho-*-*.exe' } | Get-NetFirewallRule | Where-Object Action -eq Block | Remove-NetFirewallRule";

/// The remote addresses the printed rule allows: the Tailscale and NetBird
/// range for a bridge on it, otherwise the local subnet.
fn remote_to_allow(listen: IpAddr) -> &'static str {
    match listen {
        IpAddr::V4(ip) if ip.octets()[0] == 100 && ip.octets()[1] & 0b1100_0000 == 64 => {
            "100.64.0.0/10"
        }
        _ => "LocalSubnet",
    }
}

/// `profiles` named as a sentence: "the Public profile", "the Private and
/// Public profiles".
fn profiles(profiles: &[Profile]) -> String {
    let names: Vec<_> = profiles.iter().map(|profile| profile.name()).collect();
    match names.split_last() {
        Some((last, [])) => format!("the {last} profile"),
        Some((last, rest)) => format!("the {} and {last} profiles", rest.join(", ")),
        None => String::new(),
    }
}

#[cfg(windows)]
pub(super) use probe::bridge_warning;

#[cfg(windows)]
mod probe {
    use std::{net::SocketAddr, process::Stdio, time::Duration};

    use anyhow::Context as _;
    use base64::Engine as _;

    use super::{
        read::{parse, READ_SCRIPT},
        verdict, warning, Firewall,
    };

    /// How long reading the firewall may take.
    //
    // Tripwire. On GitHub's Windows Server 2025 and Windows 11 ARM runners
    // a read took 0.7-1.6 s, and the first after boot, which waits for
    // PowerShell's "preparing modules for first use", 3.4-6.1 s. It is also
    // the 10 s macOS's two reads may take, which `machines_cli::link`'s
    // SSH_TIMEOUT counts.
    const READ_TIMEOUT: Duration = Duration::from_secs(10);

    /// What to tell a person whose firewall keeps other machines from the
    /// bridge listening on `listen`; none when it lets them through, and
    /// none, with a log line, when the firewall cannot be read.
    pub(crate) async fn bridge_warning(listen: SocketAddr) -> Option<String> {
        if listen.ip().is_loopback() {
            return None;
        }
        let firewall = match read(READ_TIMEOUT).await {
            Ok(firewall) => firewall,
            Err(error) => {
                tracing::debug!(error = %format!("{error:#}"), "could not read Windows Firewall's state");
                return None;
            }
        };
        warning(&verdict(&firewall, listen), listen)
    }

    /// The firewall as Windows PowerShell reads it, within `timeout`.
    pub(super) async fn read(timeout: Duration) -> anyhow::Result<Firewall> {
        let script: Vec<u8> = READ_SCRIPT
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let running = tokio::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand"])
            .arg(base64::engine::general_purpose::STANDARD.encode(script))
            // Windows PowerShell finds its own modules without it. One
            // PowerShell 7 set, as for a daemon started from `pwsh`, points
            // it at PowerShell 7's, as `update_unattended` found.
            .env_remove("PSModulePath")
            .stdin(Stdio::null())
            // No console window flashes up from a daemon that has none.
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .kill_on_drop(true)
            .output();
        let Ok(output) = tokio::time::timeout(timeout, running).await else {
            // The tripwire, unlike a format this does not know, says
            // something is wrong on this machine.
            tracing::warn!("reading Windows Firewall took longer than {timeout:?}");
            anyhow::bail!("reading Windows Firewall timed out");
        };
        let output = output.context("could not run powershell.exe")?;
        anyhow::ensure!(
            output.status.success(),
            "reading Windows Firewall exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        parse(&String::from_utf8_lossy(&output.stdout)).context("unrecognized firewall state")
    }
}

#[cfg(test)]
#[path = "windows_firewall_tests.rs"]
mod tests;
