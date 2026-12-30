//! Machine operations and link policy shared by the terminal and `rho machines`.

pub(crate) mod host_key;
pub(crate) mod join;
pub(crate) mod labels;
pub(crate) mod link;
pub(crate) mod macos_firewall_commands;
pub(crate) mod ssh;
pub(crate) mod ssh_hosts;
pub(crate) mod steps;

use labels::Clock;
use rho_protocol::{
    methods::{MeshList, MeshListen},
    Client, ClientError, DaemonId, ErrorCode, LinkGrant, LinkedMachine, MeshListParams,
    MeshListResponse, MeshListenParams, MeshListenResponse, VouchRefusal,
};
use std::{future::Future, time::Duration};

/// The longest connecting to another machine's bridge waits, its name
/// looked up included.
//
// Tripwire. Measured from a Linux workstation over NetBird 0.80, 10 TCP
// connects to each peer: 14 to 19 ms to two direct peers, 95 to 115 ms to
// a relayed one. 10 s is about 90 times the slowest, and lets the kernel
// send an unanswered SYN again three times (Linux resends at 1, 3 and
// 7 s) while an overlay's path comes up. The ssh step of `rho machines
// link HOST` gives ssh the same (`ssh`).
pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether `grant` is all a new link may do, as a vouch to or for the
/// machine it is given needs: one a person lowered refuses as
/// [`VouchRefusal::GrantLowered`].
pub(super) fn full_grant(grant: &LinkGrant) -> Result<(), VouchRefusal> {
    if *grant != LinkGrant::default() {
        return Err(VouchRefusal::GrantLowered);
    }
    Ok(())
}

/// How often a command waiting for another machine or a device to take
/// its string asks the daemon whether one has.
//
// A person watches the wait, so it should end within about a second of
// the other side; each ask is one read of the credential store.
pub(super) const WAIT_POLL: Duration = Duration::from_secs(1);

/// This machine and the machines linked with it; `could not {what}`
/// otherwise.
pub(super) async fn machines(client: &Client, what: &str) -> anyhow::Result<MeshListResponse> {
    client
        .request::<MeshList>(&MeshListParams::default())
        .await
        .map_err(|error| could_not(what, error))
}

/// The machine of `machines` whose daemon id is `id`.
pub(super) fn by_id<'a>(machines: &'a [LinkedMachine], id: &DaemonId) -> Option<&'a LinkedMachine> {
    machines.iter().find(|machine| machine.identity.id == *id)
}

/// Asks `poll` every [`WAIT_POLL`] until it finds what is waited for, or
/// else, once Unix second `expires_at` passes, fails with `expired`.
//
// Not `AsyncFnMut`: a task that waits like this could not be spawned.
pub(super) async fn wait_for<T, F>(
    expires_at: u64,
    expired: &str,
    mut poll: impl FnMut() -> F,
) -> anyhow::Result<T>
where
    F: Future<Output = anyhow::Result<Option<T>>>,
{
    loop {
        tokio::time::sleep(WAIT_POLL).await;
        if let Some(found) = poll().await? {
            return Ok(found);
        }
        if Clock::local().now > expires_at {
            anyhow::bail!("{expired}");
        }
    }
}

/// What a person should know of this machine's bridge, as `listening` says:
/// that it was just turned on, and what may stop it.
pub(super) fn listening_notes(listening: &MeshListenResponse) -> Vec<String> {
    let turned_on = listening.started.then(|| {
        format!(
            "turned this machine's bridge on; other machines and devices reach it at {}",
            listening.url
        )
    });
    turned_on
        .into_iter()
        .chain(listening.notes.clone())
        .collect()
}

/// Start listening, leaving bridge notices to the caller.
pub(super) async fn listen_quietly(
    client: &Client,
    what: &str,
) -> anyhow::Result<MeshListenResponse> {
    client
        .request::<MeshListen>(&MeshListenParams::default())
        .await
        .map_err(|error| could_not(what, error))
}

pub(super) fn older_daemon(what: &str) -> anyhow::Error {
    could_not_say(
        what,
        "the Rho daemon here is out of date; run `rho daemon restart` once its sessions finish, then try again",
    )
}

/// `could not {what}: …`, with what the daemon said.
pub(super) fn could_not(what: &str, error: ClientError) -> anyhow::Error {
    match error {
        ClientError::Rpc { error, .. } if error.error_code() == Some(ErrorCode::MethodNotFound) => {
            older_daemon(what)
        }
        ClientError::Rpc { error, .. } => could_not_say(what, &error.message),
        error => could_not_say(what, &error.to_string()),
    }
}

/// `could not {what}: {why}`.
pub(super) fn could_not_say(what: &str, why: &str) -> anyhow::Error {
    anyhow::anyhow!("could not {what}: {why}")
}
