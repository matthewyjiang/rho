//! Minting and redeeming machine link strings.
use super::{
    could_not, machines,
    ssh::{Remote, SshFailure, SSH_TIMEOUT},
    wait_for,
};
use rho_protocol::{
    methods::MeshLink, AnyPairing, Client, CodePairing, DaemonId, LinkedMachine,
    MeshLinkCodeResponse, MeshLinkParams, PairingIntent,
};

/// What every pairing string starts with, a link string's included.
pub(super) const PAIRING_PREFIX: &str = "rho_pair_";

/// What rho on the other machine runs to mint a link string.
pub(in crate::app) const MINT: &str = "machines link --json";

/// Links the machine that minted `pairing`: the machine linked.
pub(in crate::app) async fn redeem(
    client: &Client,
    pairing: CodePairing,
) -> anyhow::Result<LinkedMachine> {
    let what = format!("link {}", pairing.name);
    Ok(client
        .request::<MeshLink>(&MeshLinkParams::new(pairing.to_string()))
        .await
        .map_err(|error| could_not(&what, error))?
        .machine)
}

/// The daemon that minted `pairing`, a link string.
pub(in crate::app) fn minted_by(pairing: &CodePairing) -> Option<&DaemonId> {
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
pub(in crate::app) fn link_string(string: &str) -> Result<CodePairing, NoLinkString> {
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
pub(in crate::app) async fn mint_over_ssh(
    remote: &Remote<'_>,
) -> Result<(MeshLinkCodeResponse, Vec<String>), SshFailure> {
    let output = remote.run(MINT, SSH_TIMEOUT, |_| false).await?;
    let notes = String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect();
    let minted = serde_json::from_slice(&output.stdout).map_err(|error| {
        tracing::warn!(target: "rho_coding_agent::app::machines_cli::link", host = %remote.host, %error, "could not read the link string from ssh");
        SshFailure::Unreadable
    })?;
    Ok((minted, notes))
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
