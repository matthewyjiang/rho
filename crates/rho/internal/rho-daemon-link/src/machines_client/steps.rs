//! Linking one step at a time, for the TUI's Machines page: what
//! `rho machines link` does, printing nothing, asking nothing, and failing
//! with what a person can do about it ([`LinkFailure`]).

use std::time::Duration;

use rho_protocol::{
    methods::{MeshGrantUpdate, MeshLinkCode, MeshUnlink},
    Client, DaemonId, LinkGrant, LinkState, LinkedMachine, MeshGrantUpdateParams,
    MeshLinkCodeParams, MeshLinkCodeResponse, MeshListResponse, MeshUnlinkParams,
};

use super::{
    by_id, could_not,
    host_key::OfferedKey,
    join::{LinkedAll, Others, JOIN_WAIT},
    link::{self, Link, NoLinkString},
    listen_quietly, listening_notes, machines,
    ssh::{Asks, Remote, SshFailure, SSH_TIMEOUT},
};

impl LinkCode {
    /// `machine` was linked since, but not by this code.
    pub fn linked_otherwise(&mut self, machine: &LinkedMachine) {
        self.before.push(Link::of(machine));
    }
}

/// Why this machine is not linked with another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkFailure {
    /// Rho there could not be run over ssh.
    Ssh(SshFailure),
    /// Rho there is too old; its version, such as `3.11`, if it said.
    TooOld(Option<String>),
    /// The key the person trusted could not be saved, as this says.
    KeyNotSaved(String),
    /// What the person gave is no link string.
    NoLinkString(NoLinkString),
    /// The link string expired, or was used, as this says.
    CodeGone(String),
    /// The machine took the connection and stayed silent, as behind a
    /// firewall, with what to do.
    Firewall(String),
    /// Any other reason, as this machine's daemon words it.
    Other(String),
}

impl From<String> for LinkFailure {
    fn from(said: String) -> Self {
        Self::Other(said)
    }
}

/// A link string to give another machine.
#[derive(Clone, Debug)]
pub struct LinkCode {
    pub minted: MeshLinkCodeResponse,
    /// The links made before it, so that a new one shows.
    before: Vec<Link>,
}

/// This machine, and the machines linked with it.
pub async fn list(client: &Client) -> anyhow::Result<MeshListResponse> {
    machines(client, "list machines").await
}

/// Whether `target` is a pairing string rather than an ssh host.
pub fn is_pairing_string(target: &str) -> bool {
    target.starts_with(link::PAIRING_PREFIX)
}

/// The machine that minted the link string `string`, by its own name.
pub fn link_string_from(string: &str) -> Result<String, LinkFailure> {
    link::link_string(string)
        .map(|pairing| pairing.name)
        .map_err(LinkFailure::NoLinkString)
}

/// Links the ssh host `host` with this machine, once `trust`, a key the
/// person was shown, is saved. `notes` takes what a person should know of
/// either machine's bridge, whether or not the two link.
pub async fn link_host(
    client: &Client,
    host: &str,
    trust: Option<Box<OfferedKey>>,
    notes: &mut Vec<String>,
) -> Result<LinkedMachine, LinkFailure> {
    if let Some(key) = trust {
        key.trust().await.map_err(LinkFailure::KeyNotSaved)?;
    }
    let listening = listen_quietly(client, &format!("link {host}"))
        .await
        .map_err(other)?;
    notes.extend(listening_notes(&listening));
    let remote = remote(host);
    let (minted, said_there) = match link::mint_over_ssh(&remote).await {
        Ok(minted) => minted,
        Err(SshFailure::RhoTooOld) => return Err(LinkFailure::TooOld(version(&remote).await)),
        Err(failure) => return Err(LinkFailure::Ssh(failure)),
    };
    let there = said_there
        .into_iter()
        .map(|note| format!("on {host}: {note}"));
    notes.extend(there);
    redeem(client, &minted.pairing).await
}

/// Links the machine that minted the link string `string` with this one;
/// `notes` as [`link_host`]'s.
pub async fn link_code(
    client: &Client,
    string: &str,
    notes: &mut Vec<String>,
) -> Result<LinkedMachine, LinkFailure> {
    let listening = listen_quietly(client, "link the machine")
        .await
        .map_err(other)?;
    notes.extend(listening_notes(&listening));
    redeem(client, string).await
}

async fn redeem(client: &Client, string: &str) -> Result<LinkedMachine, LinkFailure> {
    let pairing = link::link_string(string).map_err(LinkFailure::NoLinkString)?;
    let listed = list(client).await.map_err(other)?;
    let linked = link::minted_by(&pairing).and_then(|id| by_id(&listed.machines, id));
    match linked {
        // Linked before: the string goes unused, and expires.
        Some(machine) => linked_already(machine),
        None => link::redeem(client, pairing).await.map_err(|error| {
            // The bridge there answers in plain text, which the daemon here
            // passes on in its own message, so there is no code to match.
            // A miss only means a page that offers less.
            let said = error.to_string();
            if said.contains("link code expired") || said.contains("may have expired, been used") {
                LinkFailure::CodeGone(said)
            } else if said.contains("check its firewall") {
                LinkFailure::Firewall(said)
            } else {
                LinkFailure::Other(said)
            }
        }),
    }
}

/// `machine`, linked with this one before, unless it ended that link: the
/// daemon makes no new one until a person unlinks it here too.
fn linked_already(machine: &LinkedMachine) -> Result<LinkedMachine, LinkFailure> {
    match machine.state {
        LinkState::Unlinked { .. } => Err(LinkFailure::Other(format!(
            "{} unlinked this machine; unlink it here too, then link again",
            machine.name
        ))),
        _ => Ok(machine.clone()),
    }
}

/// The longest rho on a new machine takes to link with the others: as long
/// as [`SSH_TIMEOUT`] allows a command, and [`JOIN_WAIT`] for the two to
/// connect first, with a fifth.
const JOIN_OTHERS_TIMEOUT: Duration =
    Duration::from_secs(SSH_TIMEOUT.as_secs() + JOIN_WAIT.as_secs() * 6 / 5);

/// Has rho on `host`, linked with this machine, `this`, link with every
/// machine this one is linked with: what came of each. By id, as `host` may
/// know this machine under another name.
pub async fn link_others(host: &str, this: &DaemonId) -> Result<Others, LinkFailure> {
    let read = |stdout: &[u8]| serde_json::from_slice::<LinkedAll>(stdout).ok();
    let remote = remote(host);
    // It fails when any machine isn't linked, having printed all the same.
    let output = remote
        .run(
            &format!("machines link {this} --all --json"),
            JOIN_OTHERS_TIMEOUT,
            |output| read(&output.stdout).is_some(),
        )
        .await;
    match output {
        Ok(output) => read(&output.stdout)
            .map(|all| all.others)
            .ok_or(LinkFailure::Ssh(SshFailure::Unreadable)),
        Err(SshFailure::RhoTooOld) => Err(LinkFailure::TooOld(version(&remote).await)),
        Err(failure) => Err(LinkFailure::Ssh(failure)),
    }
}

/// Mints a link string, with this machine listening; `notes` as
/// [`link_host`]'s.
pub async fn offer_code(client: &Client, notes: &mut Vec<String>) -> anyhow::Result<LinkCode> {
    let what = "offer a link";
    notes.extend(listening_notes(&listen_quietly(client, what).await?));
    mint_code(client).await
}

/// Mint after listening so the caller can report bridge notices first.
pub async fn mint_code(client: &Client) -> anyhow::Result<LinkCode> {
    let what = "offer a link";
    let before = machines(client, what).await?.machines;
    let minted = client
        .request::<MeshLinkCode>(&MeshLinkCodeParams::default())
        .await
        .map_err(|error| could_not(what, error))?;
    Ok(LinkCode {
        minted,
        before: before.iter().map(Link::of).collect(),
    })
}

/// Waits until a machine linked with this one by `code`; fails once it
/// expired.
pub async fn code_taken(client: &Client, code: &LinkCode) -> anyhow::Result<LinkedMachine> {
    link::linked_since(client, &code.before, code.minted.expires_at).await
}

/// Changes what a linked machine may do here.
pub async fn change_access(
    client: &Client,
    name: &str,
    update: &MeshGrantUpdateParams,
) -> anyhow::Result<LinkGrant> {
    client
        .request::<MeshGrantUpdate>(update)
        .await
        .map(|set| set.grant)
        .map_err(|error| could_not(&format!("change what {name} may do"), error))
}

/// Forgets the machine `id`, called `name`: whether it forgot this one too.
pub async fn unlink_machine(client: &Client, name: &str, id: &DaemonId) -> anyhow::Result<bool> {
    client
        .request::<MeshUnlink>(&MeshUnlinkParams::new(id.to_string()))
        .await
        .map(|unlinked| unlinked.unlinked_there)
        .map_err(|error| could_not(&format!("unlink {name}"), error))
}

pub(super) fn remote(host: &str) -> Remote<'_> {
    Remote {
        host,
        rho: None,
        asks: Asks::Nobody,
    }
}

fn other(error: anyhow::Error) -> LinkFailure {
    LinkFailure::Other(error.to_string())
}

/// The version of rho on `remote`: `3.11.2`.
pub(super) async fn full_version(remote: &Remote<'_>) -> Option<String> {
    let output = remote.run("--version", SSH_TIMEOUT, |_| false).await.ok()?;
    let said = String::from_utf8(output.stdout).ok()?;
    said.split_whitespace().nth(1).map(str::to_owned)
}

/// The major and minor version of rho on `remote`: `3.11`.
async fn version(remote: &Remote<'_>) -> Option<String> {
    let version = full_version(remote).await?;
    let mut parts = version.split('.');
    let (major, minor) = (parts.next()?, parts.next()?);
    let number = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    (number(major) && number(minor)).then(|| format!("{major}.{minor}"))
}

#[cfg(test)]
#[path = "steps_tests.rs"]
mod tests;
