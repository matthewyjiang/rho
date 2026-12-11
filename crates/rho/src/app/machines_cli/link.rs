//! `rho machines link`: linking another machine with this one, both ways,
//! in one of three ways. Over the person's own ssh to it, once: rho there
//! mints a link string (`rho machines link --json`), which this machine
//! redeems. By a link string the other machine printed. Or by printing one
//! here and waiting for the other machine to redeem it. Each way has every
//! machine it runs on listen first (`rho/mesh/listen`), so that once linked
//! either can reach the other.

use std::{
    process::{Output, Stdio},
    time::{Duration, Instant},
};

use rho_protocol::{
    methods::{MeshLink, MeshLinkCode},
    AnyPairing, Client, CodePairing, DaemonId, LinkedMachine, MeshLinkCodeParams,
    MeshLinkCodeResponse, MeshLinkParams, PairingIntent,
};

use super::{could_not, could_not_say, listen, machines, text, wait_for, Clock, Reader};
use crate::app::mesh::dial_budget::CONNECT_TIMEOUT;

/// What every pairing string starts with, a link string's included.
const PAIRING_PREFIX: &str = "rho_pair_";

/// The longest `ssh HOST rho machines link --json` runs.
//
// Tripwire, the sum of the waits it bounds and a fifth: ssh connects
// within CONNECT_TIMEOUT (10 s); sshd then gives a login at most its
// LoginGraceTime, 120 s by default, within which a password or host key
// prompt waits; rho there checks its executable within 10 s
// (`daemon::executable`), starts its daemon within 5 s (`daemon::spawn`),
// listens, waiting at most setup's PROBE_TIMEOUT (30 s) for its bridge,
// on a Mac reads its firewall in two reads of at most READ_TIMEOUT (5 s,
// `daemon_http::macos_firewall`), or on Windows in one of at most 10 s
// (`daemon_http::windows_firewall`), and mints a string in milliseconds.
// 185 s and a fifth is 222 s.
const SSH_TIMEOUT: Duration = Duration::from_secs(222);

/// `rho machines link [HOST|STRING]`, as the module says, printing the
/// machine linked, or, with `json` and neither, the link string.
pub(super) async fn run(
    client: &Client,
    reader: &Reader,
    target: Option<String>,
    json: bool,
    rho: &str,
) -> anyhow::Result<()> {
    let Some(target) = target else {
        return offer(client, json).await;
    };
    let linked = redeem(client, link_string_for(client, &target, rho).await?).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&linked)?);
    } else {
        print!("{}", text::linked(&linked, this_name(client), reader));
    }
    Ok(())
}

/// The link string for the machine `target` names: `target` itself, or
/// one rho mints on the ssh host `target`, run as `rho` there; with this
/// machine listening, as the module says, ready to [`redeem`] it.
pub(super) async fn link_string_for(
    client: &Client,
    target: &str,
    rho: &str,
) -> anyhow::Result<CodePairing> {
    if target.starts_with(PAIRING_PREFIX) {
        let pairing = link_string(target).map_err(|why| could_not_say("link", &why))?;
        listen(client, &format!("link {}", pairing.name)).await?;
        return Ok(pairing);
    }
    let what = format!("link {target}");
    listen(client, &what).await?;
    eprintln!("over ssh to {target}, once");
    let minted = mint_over_ssh(target, rho)
        .await
        .map_err(|why| could_not_say(&what, &why))?;
    link_string(&minted.pairing).map_err(|why| could_not_say(&what, &why))
}

/// Links the machine that minted `pairing`: the machine linked.
pub(super) async fn redeem(client: &Client, pairing: CodePairing) -> anyhow::Result<LinkedMachine> {
    let what = format!("link {}", pairing.name);
    Ok(client
        .request::<MeshLink>(&MeshLinkParams::new(pairing.to_string()))
        .await
        .map_err(|error| could_not(&what, error))?
        .machine)
}

/// The daemon that minted `pairing`, a link string as [`link_string_for`]
/// returns.
pub(super) fn minted_by(pairing: &CodePairing) -> Option<&DaemonId> {
    match &pairing.intent {
        PairingIntent::Link { machine, .. } => Some(machine),
        PairingIntent::Device => None,
        // `PairingIntent` is non-exhaustive: a newer string's, which
        // `link_string` refuses.
        _ => None,
    }
}

/// The link string `string` holds; why it is none, as a device's string.
fn link_string(string: &str) -> Result<CodePairing, String> {
    let pairing = match string.parse::<AnyPairing>() {
        Ok(AnyPairing::Code(pairing)) => pairing,
        Ok(AnyPairing::Token(pairing)) => return Err(device_string(&pairing.name)),
        // `AnyPairing` is non-exhaustive: a newer string's.
        Ok(_) => return Err("this rho can't read that string; update Rho here".to_owned()),
        Err(error) => return Err(format!("that is not a link string: {error}")),
    };
    match &pairing.intent {
        PairingIntent::Link { .. } => Ok(pairing),
        PairingIntent::Device => Err(device_string(&pairing.name)),
        // `PairingIntent` is non-exhaustive: a newer string's.
        _ => Err("this rho can't read that string; update Rho here".to_owned()),
    }
}

/// Why a device's pairing string, minted on `machine`, links nothing.
fn device_string(machine: &str) -> String {
    format!(
        "that string pairs a device, not a machine; on {machine} run `rho machines link` for a link string"
    )
}

/// Runs `rho machines link --json` on `host` over the person's own ssh, as
/// `rho`: the link string rho there minted once it listened. ssh connects
/// within [`CONNECT_TIMEOUT`], and is killed past [`SSH_TIMEOUT`].
async fn mint_over_ssh(host: &str, rho: &str) -> Result<MeshLinkCodeResponse, String> {
    let mut ssh = tokio::process::Command::new("ssh");
    ssh.arg("-o")
        .arg(format!("ConnectTimeout={}", CONNECT_TIMEOUT.as_secs()))
        .arg("--")
        .arg(host)
        .arg(format!("{} machines link --json", remote_program(rho)))
        // A password or host key prompt reads the terminal, not stdin.
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let started = Instant::now();
    let output = tokio::time::timeout(SSH_TIMEOUT, ssh.output())
        .await
        .map_err(|_| {
            format!(
                "ssh to {host} did not finish within SSH_TIMEOUT ({SSH_TIMEOUT:?}; waited {:.1?}); check that `ssh {host}` logs in and that `{} machines link --json` ends there",
                started.elapsed(),
                remote_program(rho)
            )
        })?
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "no `ssh` on this machine's PATH".to_owned(),
            _ => format!("could not run ssh: {error}"),
        })?;
    if !output.status.success() {
        return Err(ssh_failure(host, rho, &output));
    }
    // What rho there said as it listened, such as that its bridge stops at
    // logout, is for the person here.
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        if !line.trim().is_empty() {
            eprintln!("on {host}: {line}");
        }
    }
    serde_json::from_slice(&output.stdout).map_err(|error| {
        format!(
            "rho on {host} printed no link string ({error}): {}",
            String::from_utf8_lossy(&output.stdout).trim()
        )
    })
}

/// `rho` as the far shell runs it: quoted, except a leading `~/`, which
/// that shell expands to the home there.
fn remote_program(rho: &str) -> String {
    match rho.strip_prefix("~/") {
        Some(under) => format!("~/{}", shell_words::quote(under)),
        None => shell_words::quote(rho).into_owned(),
    }
}

/// Why `ssh host rho machines link --json` failed, as `output` says: ssh
/// itself, no `rho` there, a rho there too old to link machines, or rho
/// there refusing, in its own words.
fn ssh_failure(host: &str, rho: &str, output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or_default();
    // A remote shell exits 127 for a command it cannot find; ssh exits 255
    // for its own failures.
    match output.status.code() {
        Some(127) => format!(
            "no `{rho}` on {host}'s PATH over ssh; pass its full path there, such as --rho ~/.local/bin/rho"
        ),
        // As ssh says once its ConnectTimeout passed, connecting or in the
        // banner exchange.
        Some(255) if said.contains("timed out") => format!(
            "ssh to {host} failed: {said} (CONNECT_TIMEOUT {CONNECT_TIMEOUT:?}, as ssh's ConnectTimeout)"
        ),
        Some(255) => format!("ssh to {host} failed: {said}"),
        _ if stderr.contains("unrecognized subcommand 'machines'") => {
            format!("the rho on {host} can't link machines; update Rho on {host}")
        }
        _ => format!(
            "on {host}: {}",
            said.strip_prefix("Error: ").unwrap_or(said)
        ),
    }
}

/// `rho machines link` with no host or string: has this machine listen,
/// mints a link string, and prints it; unless `json`, waits until a
/// machine links with it.
async fn offer(client: &Client, json: bool) -> anyhow::Result<()> {
    let what = "offer a link";
    listen(client, what).await?;
    let before: Vec<DaemonId> = machines(client, what)
        .await?
        .machines
        .into_iter()
        .map(|machine| machine.identity.id)
        .collect();
    let minted = client
        .request::<MeshLinkCode>(&MeshLinkCodeParams::default())
        .await
        .map_err(|error| could_not(what, error))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&minted)?);
        return Ok(());
    }
    let until = Clock::local().moment(minted.expires_at);
    eprintln!("paste this on the other machine with `rho machines link <string>`");
    eprintln!("it works once, until {until}");
    println!("{}", minted.pairing);
    eprintln!("waiting for a machine… (Ctrl+C stops waiting; the string stays good until {until})");
    let machine = wait_for(
        minted.expires_at,
        &format!("could not {what}: no machine took the link string before it expired; run `rho machines link` again"),
        async || {
            let listed = machines(client, what).await?;
            Ok(listed
                .machines
                .into_iter()
                .find(|machine| !before.contains(&machine.identity.id)))
        },
    )
    .await?;
    println!("linked {} and {}", this_name(client), machine.name);
    Ok(())
}

/// What this machine's daemon calls it, as its hello said.
pub(super) fn this_name(client: &Client) -> &str {
    client
        .daemon_identity()
        .map_or("this machine", |this| this.name.as_str())
}

#[cfg(all(test, unix))]
#[path = "link_tests.rs"]
mod tests;
