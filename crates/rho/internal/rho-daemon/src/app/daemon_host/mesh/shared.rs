//! Passing the settings a person shares on to the linked machines, and
//! taking theirs (`rho/mesh/shared/exchange`, `docs/mesh.md`, "Shared
//! settings").
//!
//! While two machines are connected, each offers the other what it holds:
//! as they connect, whenever that changes, and whenever a machine's grant
//! here does, as one raised lets this machine take what it refused before.
//! The other takes what its rules allow and answers what the offer lacked,
//! so either call brings both up to date, and a change reaches a machine
//! that was asleep from any machine it links that has it. Nothing is owed
//! or acknowledged: an exchange that failed is made again whole, and a
//! change taken twice changes nothing.
//!
//! What may be given and taken is decided by [`SharedStore`]: this file
//! only says which linked machine it is, read off the connection and never
//! off the message.

use std::{sync::Arc, time::Duration};

use rho_protocol::{
    methods::{MeshSharedExchange, SharedExchange, SharedWriter, MESH_SHARED_EXCHANGE},
    Caller, Client, ClientError, DaemonFeature, DaemonIdentity, ErrorCode, RpcError,
};

use tokio::time::Instant;

use super::Mesh;
use crate::app::{
    daemon_host::{
        bridge_calls::log_failure,
        shared_setup::{Came, Offer, SharedStore},
    },
    mesh::supervisor::{Exchange, Exchanging},
};

/// The first wait before an exchange that failed is made again, doubled
/// after each failure up to [`MAX_RETRY`]: a refused notice's waits
/// (`mesh::outbox`), as here too a machine could not read or save.
const MIN_RETRY: Duration = Duration::from_secs(2);

/// The longest wait before an exchange that failed is made again.
const MAX_RETRY: Duration = Duration::from_secs(60);

/// The longest one exchange waits for its answer before it is made again.
//
// A tripwire, as long as a silent link is kept
// (`mesh::supervisor::ping::PING_TIMEOUT`). An exchange that changed all 31
// shared items, writing 26 to config.toml, took 0.5 to 1.2 s on an NVMe
// disk, in 141 syncs, so 60 s is reached at about 420 ms per sync. The far
// machine finishes one given up on here, and keeps what it took of one its
// own shutdown ends: the next brings the rest.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(60);

/// Exchanges what `shared` holds with each connected machine whose rho
/// shares settings, and lists the others while they are connected.
pub(super) fn exchange(shared: Arc<SharedStore>) -> Exchange {
    Arc::new(move |over| {
        let shared = Arc::clone(&shared);
        Box::pin(async move {
            shared.connected(&over.machine.id).await;
            if over
                .client
                .daemon_features()
                .contains(&DaemonFeature::SharedSetup)
            {
                keep_exchanging(&shared, over).await;
            } else {
                let _listed = shared.outdated(&over.machine.id);
                // Dropped with the connection.
                std::future::pending::<()>().await;
            }
        })
    })
}

/// Notes that `machine` is linked with this one no more, so it is no longer
/// among those that share.
pub(super) fn unlinked(shared: &Arc<SharedStore>, machine: &DaemonIdentity) {
    let (shared, machine) = (Arc::clone(shared), machine.clone());
    tokio::spawn(async move {
        if let Err(why) = shared.unlinked(&machine.id).await {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::mesh::shared", machine = %machine.name, daemon = %machine.id, why = %why.message, "could not note that an unlinked machine shares no settings with this one");
        }
    });
}

/// Forgets who shares of the machines unlinked while this daemon could not
/// note it, as one that ended just then.
pub(super) fn keep_linked(shared: &Arc<SharedStore>) {
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        if let Err(why) = shared.keep_linked().await {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::mesh::shared", why = %why.message, "could not check which machines that share settings are still linked");
        }
    });
}

/// Exchanges with one machine for as long as the two are connected.
async fn keep_exchanging(shared: &Arc<SharedStore>, over: Exchanging) {
    let Exchanging {
        machine,
        client,
        mut grants,
    } = over;
    let mut held = shared.changed();
    // What it was last offered, whether or not that went through, and as
    // which start of its sharing. One that says by a call that it started
    // is offered the same once more, as only its answer is sure to hold all
    // its settings.
    //
    // A change to nothing it is given, as to this machine's config alone,
    // sends nothing, nor does one that a failed exchange made here or
    // there: two machines that both fail would otherwise wake each other at
    // once.
    let mut last: Option<(SharedExchange, Option<SharedWriter>)> = None;
    // When to offer the same again, after a failure.
    let mut again: Option<Instant> = None;
    let mut retry = MIN_RETRY;
    loop {
        held.mark_unchanged();
        if again.is_some_and(|at| at <= Instant::now()) {
            (last, again) = (None, None);
        }
        match offer(shared, &machine, &client, &mut last).await {
            Ok(Offered::Told) => {
                // Its answer may have changed what it is to be offered, as
                // once it says that it shares.
                (again, retry) = (None, MIN_RETRY);
                continue;
            }
            Ok(Offered::Nothing) => {}
            Err(OfferFailed::Over) => return,
            Err(OfferFailed::Again(why)) => {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::shared", machine = %machine.name, daemon = %machine.id, %why, "could not exchange shared settings with a linked machine; trying again after a wait");
                again = Some(Instant::now() + retry);
                retry = (retry * 2).min(MAX_RETRY);
            }
        }
        let due = async {
            match again {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            Ok(()) = held.changed() => {}
            // What it offered before may be taken now.
            () = grants.changed() => last = None,
            () = due => {}
        }
    }
}

/// What came of [`offer`].
enum Offered {
    /// It was offered something new, and its answer taken.
    Told,
    /// It was offered all there is before.
    Nothing,
}

/// Why an offer did not go through.
enum OfferFailed {
    /// Nothing more goes over this connection; the next one offers.
    Over,
    /// It may go through later.
    Again(String),
}

/// Offers `machine` what `shared` has for it, over `client`, unless that
/// is what it was offered `last`, and takes what it answers.
async fn offer(
    shared: &Arc<SharedStore>,
    machine: &DaemonIdentity,
    client: &Client,
    last: &mut Option<(SharedExchange, Option<SharedWriter>)>,
) -> Result<Offered, OfferFailed> {
    let again = |error: RpcError| OfferFailed::Again(error.message);
    let Offer { brings, to, heard } = shared.offer_to(&machine.id).await.map_err(again)?;
    let offered = (brings, to);
    if last.as_ref() == Some(&offered) {
        return Ok(Offered::Nothing);
    }
    let (offered, _) = last.insert(offered);
    let asked = client.request::<MeshSharedExchange>(offered);
    let answered = match tokio::time::timeout(EXCHANGE_TIMEOUT, asked).await {
        Ok(Ok(answered)) => answered,
        // Its rho shares settings but does not pass them on: the next
        // connection asks again.
        Ok(Err(ClientError::Rpc { error, .. }))
            if matches!(
                error.error_code(),
                Some(ErrorCode::MethodNotFound | ErrorCode::NotForLinkedMachines)
            ) =>
        {
            return Err(OfferFailed::Over)
        }
        Ok(Err(error @ (ClientError::Rpc { .. } | ClientError::DecodeResult { .. }))) => {
            return Err(OfferFailed::Again(error.to_string()))
        }
        Ok(Err(_)) => return Err(OfferFailed::Over),
        Err(_) => {
            return Err(OfferFailed::Again(format!(
                "no answer within EXCHANGE_TIMEOUT ({EXCHANGE_TIMEOUT:?})"
            )))
        }
    };
    // What it lacks of ours goes with the next offer.
    take(shared, machine, Came::AsAnswer(heard), answered)
        .await
        .map_err(again)?;
    Ok(Offered::Told)
}

/// Has `shared` take what `sender`'s own connection brought: what `sender`
/// lacks.
async fn take(
    shared: &Arc<SharedStore>,
    sender: &DaemonIdentity,
    came: Came,
    brought: SharedExchange,
) -> Result<SharedExchange, RpcError> {
    let (shared, id) = (Arc::clone(shared), sender.id.clone());
    // On its own, as a connection that ends or is replaced drops what waits
    // on it, which must not stop a setting halfway through its write.
    let exchanged = tokio::spawn(async move { shared.exchange(&id, came, brought).await })
        .await
        .map_err(|error| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("the exchange did not finish: {error}"),
            )
        })??;
    if exchanged.refused > 0 {
        tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::shared", machine = %sender.name, daemon = %sender.id, refused = exchanged.refused, "refused shared settings a linked machine passed on");
    }
    Ok(exchanged.answer)
}

impl Mesh {
    /// Answers `rho/mesh/shared/exchange` for `caller`, which must be a
    /// linked machine's own connection.
    pub(super) async fn exchange_with_peer(
        &self,
        caller: Caller,
        offered: SharedExchange,
    ) -> Result<SharedExchange, RpcError> {
        let peer = Self::calling_machine(&caller, MESH_SHARED_EXCHANGE)?;
        let answered = take(self.shared()?, peer, Came::AsCall, offered).await;
        log_failure(&caller, "take a linked machine's shared settings", answered)
    }
}
