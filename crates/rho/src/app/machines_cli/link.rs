//! `rho machines link`: linking another machine with this one, both ways,
//! in one of three ways. Over the person's own ssh to it, once: rho there
//! mints a link string (`rho machines link --json`), which this machine
//! redeems. By a link string the other machine printed. Or by printing one
//! here and waiting for the other machine to redeem it. Each way has every
//! machine it runs on listen first (`rho/mesh/listen`), so that once linked
//! either can reach the other.

use rho_protocol::{
    methods::{MeshLink, MeshLinkCode},
    AnyPairing, Client, CodePairing, DaemonId, LinkedMachine, MeshLinkCodeParams,
    MeshLinkCodeResponse, MeshLinkParams, PairingIntent,
};

use super::{
    could_not, could_not_say, listen, machines,
    ssh::{Asks, Remote, SshFailure, SSH_TIMEOUT},
    text, wait_for, Clock, Reader,
};

/// What every pairing string starts with, a link string's included.
pub(super) const PAIRING_PREFIX: &str = "rho_pair_";

/// What rho on the other machine runs to mint a link string.
const MINT: &str = "machines link --json";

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
        let pairing = link_string(target).map_err(|why| could_not_say("link", &why.to_string()))?;
        listen(client, &format!("link {}", pairing.name)).await?;
        return Ok(pairing);
    }
    let what = format!("link {target}");
    listen(client, &what).await?;
    eprintln!("over ssh to {target}");
    let remote = Remote {
        host: target,
        rho,
        asks: Asks::Terminal,
    };
    let (minted, notes) = mint_over_ssh(&remote)
        .await
        .map_err(|why| could_not_say(&what, &why.said(&remote, MINT)))?;
    for note in notes {
        eprintln!("on {target}: {note}");
    }
    link_string(&minted.pairing).map_err(|why| could_not_say(&what, &why.to_string()))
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

/// Why a string links no machine.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NoLinkString {
    /// A device's pairing string, minted on `machine`.
    #[error("that string pairs a device, not a machine; on {machine} run `rho machines link` for a link string")]
    ForDevice { machine: String },
    /// A string of a newer rho.
    #[error("this rho can't read that string; update Rho here")]
    Newer,
    #[error("that is not a link string: {0}")]
    Malformed(String),
}

/// The link string `string` holds; why it is none, as a device's string.
pub(super) fn link_string(string: &str) -> Result<CodePairing, NoLinkString> {
    let for_device = |machine: String| Err(NoLinkString::ForDevice { machine });
    let pairing = match string.parse::<AnyPairing>() {
        Ok(AnyPairing::Code(pairing)) => pairing,
        Ok(AnyPairing::Token(pairing)) => return for_device(pairing.name),
        // `AnyPairing` is non-exhaustive: a newer string's.
        Ok(_) => return Err(NoLinkString::Newer),
        Err(error) => return Err(NoLinkString::Malformed(error.to_string())),
    };
    match &pairing.intent {
        PairingIntent::Link { .. } => Ok(pairing),
        PairingIntent::Device => for_device(pairing.name),
        // `PairingIntent` is non-exhaustive: a newer string's.
        _ => Err(NoLinkString::Newer),
    }
}

/// Runs `rho machines link --json` on `remote`: the link string rho there
/// minted once it listened, and what it said for the person meanwhile, such
/// as that its bridge stops at logout.
pub(super) async fn mint_over_ssh(
    remote: &Remote<'_>,
) -> Result<(MeshLinkCodeResponse, Vec<String>), SshFailure> {
    let output = remote.run(MINT, SSH_TIMEOUT, |_| false).await?;
    let notes = String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect();
    let minted = serde_json::from_slice(&output.stdout).map_err(|error| {
        tracing::warn!(host = %remote.host, %error, "could not read the link string from ssh");
        SshFailure::Unreadable
    })?;
    Ok((minted, notes))
}

/// `rho machines link` with no host or string: has this machine listen,
/// mints a link string, and prints it; unless `json`, waits until a
/// machine links with it.
async fn offer(client: &Client, json: bool) -> anyhow::Result<()> {
    let what = "offer a link";
    listen(client, what).await?;
    let before: Vec<Link> = (machines(client, what).await?.machines.iter())
        .map(Link::of)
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
    let machine = linked_since(client, &before, minted.expires_at).await?;
    println!("linked {} and {}", this_name(client), machine.name);
    Ok(())
}

/// One link with a machine: unlinked and linked again, it has another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Link {
    machine: DaemonId,
    linked_at: u64,
}

impl Link {
    pub(super) fn of(machine: &LinkedMachine) -> Self {
        Self {
            machine: machine.identity.id.clone(),
            linked_at: machine.linked_at,
        }
    }
}

/// Waits until a machine is linked with this one by a link not in `before`,
/// as by the link string that expires at Unix second `expires_at`, and
/// fails then.
pub(super) async fn linked_since(
    client: &Client,
    before: &[Link],
    expires_at: u64,
) -> anyhow::Result<LinkedMachine> {
    let what = "offer a link";
    wait_for(
        expires_at,
        &format!("could not {what}: no machine took the link string before it expired; run `rho machines link` again"),
        || async move {
            let listed = machines(client, what).await?;
            Ok(listed
                .machines
                .into_iter()
                .find(|machine| !before.contains(&Link::of(machine))))
        },
    )
    .await
}

/// What this machine's daemon calls it, as its hello said.
pub(super) fn this_name(client: &Client) -> &str {
    client
        .daemon_identity()
        .map_or("this machine", |this| this.name.as_str())
}
