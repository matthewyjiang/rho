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
    rho: Option<&str>,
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
    rho: Option<&str>,
) -> anyhow::Result<CodePairing> {
    if target.starts_with(PAIRING_PREFIX) {
        let pairing = link_string(target).map_err(|why| could_not_say("link", &why))?;
        listen(client, &format!("link {}", pairing.name)).await?;
        return Ok(pairing);
    }
    let what = format!("link {target}");
    listen(client, &what).await?;
    eprintln!("over ssh to {target}");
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
async fn mint_over_ssh(host: &str, rho: Option<&str>) -> Result<MeshLinkCodeResponse, String> {
    let ssh = |command: &str| {
        tokio::process::Command::new("ssh")
            .arg("-o")
            .arg(format!("ConnectTimeout={}", CONNECT_TIMEOUT.as_secs()))
            .arg("--")
            .arg(host)
            .arg(command)
            // A password or host key prompt reads the terminal, not stdin.
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
    };
    let started = Instant::now();
    let output = tokio::time::timeout(SSH_TIMEOUT, async {
        // A native Windows ssh host may have rho but no POSIX shell.
        let output = ssh(&remote_command(rho.unwrap_or("rho"))).await?;
        if rho.is_none() && output.status.code() == Some(127) && output.stdout.is_empty() {
            ssh(FIND_RHO).await
        } else {
            Ok(output)
        }
    })
        .await
        .map_err(|_| {
            tracing::warn!(%host, limit = ?SSH_TIMEOUT, waited = ?started.elapsed(), "timed out linking over ssh");
            format!("ssh to {host} didn't finish; check that you can log in and run `rho machines link --json` there")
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
        tracing::warn!(%host, %error, "could not read the link string from ssh");
        format!("could not read the link code from {host}; check that `rho machines link --json` prints only the code and its expiry")
    })
}

/// Don't run another copy when a program on PATH itself returned 127.
/// Report a search miss separately from a failure running a found copy.
const FIND_RHO: &str = r#"sh -c 'if command -v rho >/dev/null 2>&1; then exit 127; fi
for dir in "$HOME/.local/bin" "${MISE_DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/mise}/shims"; do
  if [ -f "$dir/rho" ] && [ -x "$dir/rho" ]; then exec "$dir/rho" machines link --json; fi
done
echo "rho not found" >&2
exit 127'"#;

/// Quote the path except for a leading `~/`, expanded on the host.
fn remote_command(rho: &str) -> String {
    let program = match rho.strip_prefix("~/") {
        Some(under) => format!("~/{}", shell_words::quote(under)),
        None => shell_words::quote(rho).into_owned(),
    };
    format!("{program} machines link --json")
}

/// Why `ssh host rho machines link --json` failed, as `output` says: ssh
/// itself, no `rho` there, a rho there too old to link machines, or rho
/// there refusing, in its own words.
fn ssh_failure(host: &str, rho: Option<&str>, output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or_default();
    // A remote shell exits 127 for a command it cannot find; ssh exits 255
    // for its own failures.
    match output.status.code() {
        Some(127) => match rho {
            Some(path) => format!("could not run `{path}` on {host}; check the path or omit --rho to search for Rho"),
            None if said == "rho not found" => format!("couldn't find Rho on {host}; pass --rho /path/to/rho or, if Rho isn't installed, run `curl -fsSL https://matthewyjiang.github.io/rho/install.sh | sh` there"),
            None => format!("could not start Rho on {host}; check `rho --version` there or pass --rho /path/to/rho"),
        },
        // As ssh says once its ConnectTimeout passed, connecting or in the
        // banner exchange.
        Some(255) if said.contains("timed out") => {
            tracing::warn!(%host, limit = ?CONNECT_TIMEOUT, %said, "ssh connection timed out");
            format!("can't reach {host}; check that it's awake and online")
        }
        Some(255) => format!("ssh to {host} failed: {said}"),
        _ if stderr.contains("unrecognized subcommand 'machines'") => {
            format!("Rho on {host} is too old to link machines; run `rho update` there")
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
