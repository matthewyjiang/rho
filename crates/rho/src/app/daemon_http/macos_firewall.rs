//! Whether the macOS application firewall lets other machines reach the
//! bridge, read from `socketfilterfw` as a person without root may, so
//! `rho daemon bridge setup` and `rho/mesh/listen` can say what to run
//! when it does not (`docs/bridge.md`).
//!
//! The firewall lets a peer finish the TCP handshake and then drops what it
//! sends, so a blocked bridge looks like one that hangs. A launchd service
//! never gets the "accept incoming connections?" prompt, and rho is ad-hoc
//! signed, so "automatically allow signed software" does not cover it.
//!
//! What the parser reads, and what it concludes, is what macOS 15 and 26
//! printed on GitHub's runners, with a listener built and ad-hoc signed as
//! rho is, connected to on the runner's own address (the receipt is in the pull
//! request that added this module):
//! - `--getglobalstate`: `Firewall is disabled. (State = 0)`, `Firewall is
//!   enabled. (State = 1)`, or, with "block all incoming connections",
//!   `Firewall is blocking all non-essential incoming connections.
//!   (State = 2)`. State 2 dropped even an allowed program's connections.
//! - `--listapps`: `N : <path> ` with `(Allow incoming connections)` or
//!   `(Block incoming connections)` on the next line. A program not listed
//!   got no answer while the firewall was on, though `--getappblocked`
//!   called it "permitted", so this never asks that. `--add` lists it as
//!   allowed; `--unblockapp` turns a listed block into an allow and does
//!   nothing for a program not listed. A listed symlink covered the file it
//!   points to and the other way round, and a new file renamed over a listed
//!   path stayed allowed.
//! - Connections to `127.0.0.1` were answered whatever the firewall said,
//!   so a bridge on loopback, behind a proxy, is never warned about.

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
};

/// The firewall's own command line tool.
const SOCKETFILTERFW: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";

/// The firewall's global setting, as `--getglobalstate` prints it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GlobalState {
    Off,
    On,
    /// "Block all incoming connections": every program's, allowed or not.
    BlockAll,
}

/// The firewall's setting for one listed program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listed {
    Allow,
    Block,
}

/// What the firewall does with connections to the bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// They reach it.
    Allows,
    /// The bridge's program is not allowed.
    BlocksProgram,
    /// Every connection is blocked; `program_allowed` says whether the
    /// program is also allowed once that is turned off.
    BlocksAll { program_allowed: bool },
}

/// The state `--getglobalstate` printed, as `Firewall is … (State = N)`.
fn parse_global_state(output: &str) -> Option<GlobalState> {
    let state = output.trim().strip_suffix(')')?.rsplit_once("(State = ")?.1;
    match state {
        "0" => Some(GlobalState::Off),
        "1" => Some(GlobalState::On),
        "2" => Some(GlobalState::BlockAll),
        _ => None,
    }
}

/// The programs `--listapps` printed, with their setting; `None` when a
/// program line is not followed by its setting.
fn parse_listed(output: &str) -> Option<Vec<(PathBuf, Listed)>> {
    let mut lines = output.lines().map(str::trim);
    let mut listed = Vec::new();
    while let Some(line) = lines.next() {
        let Some((number, path)) = line.split_once(" : ") else {
            continue;
        };
        if number.parse::<u32>().is_err() {
            continue;
        }
        let setting = match lines.next()? {
            "(Allow incoming connections)" => Listed::Allow,
            "(Block incoming connections)" => Listed::Block,
            _ => return None,
        };
        listed.push((PathBuf::from(path), setting));
    }
    Some(listed)
}

/// What the firewall in `state`, listing `listed`, does with connections
/// to the program for which `is_program` holds, listening on `listen`.
fn verdict(
    state: GlobalState,
    listed: &[(PathBuf, Listed)],
    is_program: impl Fn(&Path) -> bool,
    listen: IpAddr,
) -> Verdict {
    if listen.is_loopback() {
        return Verdict::Allows;
    }
    let program_allowed = listed
        .iter()
        .any(|(path, setting)| *setting == Listed::Allow && is_program(path));
    match state {
        GlobalState::Off => Verdict::Allows,
        GlobalState::On if program_allowed => Verdict::Allows,
        GlobalState::On => Verdict::BlocksProgram,
        GlobalState::BlockAll => Verdict::BlocksAll { program_allowed },
    }
}

/// What to tell a person whose firewall does `verdict` to `program`; none
/// when it lets connections through.
fn warning(verdict: Verdict, program: &Path) -> Option<String> {
    let allow = || {
        format!(
            "{}. A rho update can make macOS block it again; linking or pairing checks again",
            allow_commands(&program.to_string_lossy())
        )
    };
    match verdict {
        Verdict::Allows => None,
        Verdict::BlocksProgram => Some(format!(
            "the macOS firewall blocks incoming connections to {}, so other machines and devices reach this machine but get no answer; allow it with {}",
            program.display(),
            allow()
        )),
        Verdict::BlocksAll {
            program_allowed: true,
        } => Some(blocks_all()),
        Verdict::BlocksAll {
            program_allowed: false,
        } => Some(format!("{}, then allow rho with {}", blocks_all(), allow())),
    }
}

/// Why nothing reaches this machine with "block all incoming connections"
/// on, and the command that turns it off.
fn blocks_all() -> String {
    format!(
        "the macOS firewall blocks all incoming connections, so other machines and devices reach this machine but get no answer; turn off \"Block all incoming connections\" with `sudo {SOCKETFILTERFW} --setblockall off`"
    )
}

/// The two commands that allow `program` through the firewall: `--add`
/// lists it as allowed, and `--unblockapp` allows it where it was listed as
/// blocked.
fn allow_commands(program: &str) -> String {
    let program = shell_words::quote(program);
    format!(
        "`sudo {SOCKETFILTERFW} --add {program}` and `sudo {SOCKETFILTERFW} --unblockapp {program}`"
    )
}

#[cfg(target_os = "macos")]
pub(super) use probe::bridge_warning;

#[cfg(target_os = "macos")]
mod probe {
    use std::{net::IpAddr, path::Path, time::Duration};

    use anyhow::Context as _;

    use super::{parse_global_state, parse_listed, verdict, warning, SOCKETFILTERFW};

    /// How long one `socketfilterfw` read may take.
    //
    // Tripwire. Each read took 10-35 ms on GitHub's macOS 15 and 26 runners.
    const READ_TIMEOUT: Duration = Duration::from_secs(5);

    /// What to tell a person whose firewall keeps other machines from the
    /// bridge `program` runs, listening on `listen`; none when it lets them
    /// through, and none, with a log line, when the firewall cannot be read.
    pub(crate) async fn bridge_warning(program: &Path, listen: IpAddr) -> Option<String> {
        match read(program, listen).await {
            Ok(warning) => warning,
            Err(error) => {
                tracing::debug!(error = %format!("{error:#}"), "could not read the macOS firewall's state");
                None
            }
        }
    }

    async fn read(program: &Path, listen: IpAddr) -> anyhow::Result<Option<String>> {
        let state = parse_global_state(&socketfilterfw("--getglobalstate").await?)
            .context("unrecognized --getglobalstate output")?;
        let listed = parse_listed(&socketfilterfw("--listapps").await?)
            .context("unrecognized --listapps output")?;
        let is_program = |listed: &Path| {
            listed == program || same_file::is_same_file(listed, program).unwrap_or(false)
        };
        Ok(warning(
            verdict(state, &listed, is_program, listen),
            program,
        ))
    }

    /// What `socketfilterfw <flag>` prints.
    pub(super) async fn socketfilterfw(flag: &str) -> anyhow::Result<String> {
        let running = tokio::process::Command::new(SOCKETFILTERFW)
            .arg(flag)
            .kill_on_drop(true)
            .output();
        let Ok(output) = tokio::time::timeout(READ_TIMEOUT, running).await else {
            // The tripwire, unlike a format this does not know, says
            // something is wrong on this Mac.
            tracing::warn!(
                "{SOCKETFILTERFW} {flag} took longer than READ_TIMEOUT ({READ_TIMEOUT:?})"
            );
            anyhow::bail!("{SOCKETFILTERFW} {flag} timed out");
        };
        let output = output.with_context(|| format!("could not run {SOCKETFILTERFW} {flag}"))?;
        anyhow::ensure!(
            output.status.success(),
            "{SOCKETFILTERFW} {flag} exited with {}",
            output.status
        );
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

#[cfg(test)]
#[path = "macos_firewall_tests.rs"]
mod tests;
