//! Vouching for a device (`docs/mesh.md`, "Vouching for a device"), both
//! sides of it.
//!
//! On the vouching machine, `rho/device/vouch` ([`vouch`]): a person's
//! client on our own socket needs no pairing here, but our bridge must be
//! running, before the other machine is asked and still when its code is
//! handed out. Through the bridge the client must have paired here
//! directly, not by vouch. The linked machine must be connected and take
//! vouches ([`DaemonFeature::JoinOnce`]). It is then asked over the live
//! link for a code, which is handed to the client as that machine's
//! pairing string; its token never passes through here.
//! A device paired here keeps that this machine vouched for it there, so its
//! row says so ([`DeviceOrigins::vouched_to`]).
//!
//! On the machine vouched to, `rho/mesh/device/mint`
//! ([`Mesh::mint_vouched`]): only a linked machine's own connection asks,
//! and only as this machine's setting and its grant to that machine allow
//! ([`vouch_setting::admits`]). The code minted is an ordinary device's, which the
//! client redeems at this machine's bridge, recorded as vouched for by the
//! asking machine. This machine passes no vouch on.
//!
//! Each refusal is [`ErrorCode::VouchRefused`], whose data says why, worded
//! here for the person the client shows it to.

use std::sync::Arc;

use rho_protocol::{
    methods::MeshDeviceMint, Caller, ClientError, DaemonIdentity, DeviceClientId,
    DeviceVouchParams, ErrorCode, LinkState, MeshAcceptVouchedParams, MeshAcceptVouchedResponse,
    MeshDeviceMintParams, RpcError, VouchRefusal, VouchedPairing,
};
use rho_providers::credentials::CredentialStore;

use super::{
    load_links, not_linked, revoke,
    vouching::{far_reason, no_answer, vouch_peer, vouch_refused, Unasked},
    Mesh,
};
use crate::{
    app::{
        daemon_host::{
            auth::off_workers,
            bridge_calls::{log_call, log_failure, log_polled, mint_code, open_bridge_store},
            mcp_secrets::store_error,
        },
        daemon_http::{
            device_origins::{DeviceOrigins, NotDirect, Vouch},
            device_pair::{self, Minting},
            reached::{self, Audience},
        },
        mcp_server::token_store,
        mesh::{
            store::NotLinked,
            supervisor::{self, Links, TELL_TIMEOUT},
            vouch as vouch_setting,
        },
    },
    daemon::DaemonPaths,
};

impl Mesh {
    /// Answers `rho/mesh/device/mint` for `caller`, which must be a linked
    /// machine's own connection.
    pub(super) async fn mint_vouched(
        &self,
        caller: Caller,
        params: MeshDeviceMintParams,
    ) -> Result<VouchedPairing, RpcError> {
        let Some(peer) = caller.bridge_peer().cloned() else {
            return log_failure(
                &caller,
                "mint a code for a vouched device",
                Err(refused(VouchRefusal::NotALink, "this machine")),
            );
        };
        let this = self.this_machine()?.clone();
        let MeshDeviceMintParams {
            client_id, label, ..
        } = params;
        let vouched_by = peer.id.clone();
        let minted_for = client_id.clone();
        let minted = off_workers(move || {
            let identity = this.identity();
            let links = load_links()?;
            let link = links.find(vouched_by.as_str()).map_err(not_linked)?;
            vouch_setting::admits(vouch_setting::accepted(this.state_dir()), &link.may_here)
                .map_err(|why| refused(why, &identity.name))?;
            let paired = mint_code(Minting::Vouched(Vouch {
                client_id,
                vouched_by,
            }))?;
            Ok(VouchedPairing::new(
                paired.pairing.to_string(),
                paired.expires_at,
                identity,
            ))
        })
        .await?;
        let minted = log_polled(&caller, "mint a code for a vouched device", minted)?;
        tracing::info!(
            machine = %peer.name,
            daemon = %peer.id,
            device = ?label,
            client_id = %minted_for,
            "minted a pairing code for a device a linked machine vouched for"
        );
        Ok(minted)
    }

    /// Answers `rho/mesh/accept_vouched`, telling each linked machine at
    /// once whether this one takes its vouches now.
    pub(super) async fn set_accept_vouched(
        &self,
        caller: Caller,
        params: MeshAcceptVouchedParams,
    ) -> Result<MeshAcceptVouchedResponse, RpcError> {
        let state_dir = self.this_machine()?.state_dir().to_path_buf();
        let accept = params.accept;
        let set = off_workers(move || {
            vouch_setting::set_accepted(&state_dir, accept)
                .map_err(|error| RpcError::new(ErrorCode::InternalError, format!("{error:#}")))
        })
        .await?;
        log_failure(
            &caller,
            "change whether this machine accepts vouched devices",
            set,
        )?;
        log_call(
            &caller,
            if accept {
                "turned on accepting devices vouched for by linked machines"
            } else {
                "turned off accepting devices vouched for by linked machines"
            },
        );
        if let Some(links) = self.links() {
            links.refresh();
        }
        Ok(MeshAcceptVouchedResponse::new(accept))
    }
}

/// Answers `rho/device/vouch` for `caller` through `links`, the links this
/// daemon keeps up, if it keeps any.
pub(in crate::app::daemon_host) async fn vouch(
    links: Option<&Links>,
    caller: &Caller,
    params: DeviceVouchParams,
) -> Result<VouchedPairing, RpcError> {
    let links = links.ok_or_else(|| {
        RpcError::new(
            ErrorCode::InternalError,
            "this daemon keeps no links to vouch over",
        )
    })?;
    // Protocol admission already requires Answer and excludes linked machines.
    let source = match caller.bridge_device() {
        Some(_) => Source::Bridge,
        None => Source::Socket(&caller.client.name),
    };
    let client_id = params.client_id.clone();
    let vouched = log_polled(
        caller,
        "vouch for a device",
        vouch_over(links, source, params).await,
    )?;
    tracing::info!(
        connection = ?caller.connection,
        client = ?caller.client.name,
        by_device = ?caller.bridge_device(),
        device = ?vouched.device,
        client_id = %client_id,
        machine = %vouched.pairing.machine.name,
        daemon = %vouched.pairing.machine.id,
        "vouched for a device to a linked machine"
    );
    Ok(vouched.pairing)
}

/// What a vouch can't do without a running bridge here.
const NO_VOUCH: &str = "this machine cannot vouch for a device";

/// The store of the bridge here, which vouching needs to run where others
/// can reach it: an MCP client's token alone opens loopback, which lets no
/// device in. Asked before the linked machine mints a code and again before
/// the code is handed out.
fn reachable_store() -> Result<Arc<dyn CredentialStore>, RpcError> {
    let store = open_bridge_store(NO_VOUCH)?;
    let home = DaemonPaths::of_this_process().map_err(store_error)?.home;
    match reached::audience(&home).map_err(store_error)? {
        Some(Audience::ThisMachine) => Err(refused(
            VouchRefusal::NotReachable,
            &device_pair::machine_name(),
        )),
        // One that stopped since the store was opened is seen at the next
        // ask.
        Some(Audience::Others) | None => Ok(store),
    }
}

/// What authorizes the vouch, both before and after the linked machine mints.
#[derive(Clone, Copy)]
enum Source<'a> {
    Socket(&'a str),
    Bridge,
}

/// Update the device list even for socket calls (`rho machines pair --all`),
/// and refuse a vouch that no longer stands: a bridge call's once the paired
/// device is gone, a socket call's once the bridge stopped.
async fn keep_vouched_to(
    source: Source<'_>,
    client_id: DeviceClientId,
    machine: &DaemonIdentity,
) -> Result<(), RpcError> {
    let id = machine.id.clone();
    let kept = off_workers(move || {
        let _no_revoke_meanwhile = revoke::revoking_here();
        let store = reachable_store()?;
        token_store::update_in(store.as_ref(), |origins: &mut DeviceOrigins| {
            let tokens = token_store::load(store.as_ref())?;
            Ok(origins.vouched_to(&tokens, &client_id, &id))
        })
        .map_err(store_error)
    })
    .await;
    match (source, kept.and_then(|kept| kept)) {
        // Revoked here while the other machine minted: never hand out its code.
        (Source::Bridge, Ok(false)) => Err(refused(VouchRefusal::UnknownClient, &machine.name)),
        (_, Ok(_)) => Ok(()),
        (_, Err(error)) if VouchRefusal::of(&error) == Some(VouchRefusal::NotReachable) => {
            Err(error)
        }
        (Source::Socket(_), Err(error))
            if error.error_code() == Some(ErrorCode::BridgeNotSetUp) =>
        {
            // Stopped here while the other machine minted.
            Err(error)
        }
        (_, Err(error)) => {
            tracing::warn!(why = %error.message, "could not keep where this machine vouched for a device; its row leaves that machine out");
            Ok(())
        }
    }
}

/// The far machine's pairing and the label sent with the request.
struct Vouched {
    device: String,
    pairing: VouchedPairing,
}

/// Through the bridge, only a device paired here directly can be vouched for.
async fn direct_device(
    links: &Links,
    machine: &str,
    client_id: DeviceClientId,
) -> Result<String, RpcError> {
    off_workers(move || {
        let store = reachable_store()?;
        let tokens = token_store::load(store.as_ref()).map_err(store_error)?;
        let origins: DeviceOrigins = token_store::load(store.as_ref()).map_err(store_error)?;
        Ok::<_, RpcError>(origins.direct(&tokens, &client_id))
    })
    .await??
    .map_err(|not| match not {
        NotDirect::Unknown => refused(VouchRefusal::UnknownClient, machine),
        NotDirect::Vouched(vouched_by) => {
            let by = links
                .find(vouched_by.as_str())
                .map_or_else(|| vouched_by.to_string(), |by| by.name);
            let error = refused(VouchRefusal::VouchedDevice { vouched_by }, machine);
            RpcError {
                message: format!(
                    "the device was vouched for to this machine by {by}, so this machine doesn't vouch for it; pair directly on {machine}"
                ),
                ..error
            }
        }
    })
}

async fn vouch_over(
    links: &Links,
    source: Source<'_>,
    params: DeviceVouchParams,
) -> Result<Vouched, RpcError> {
    let DeviceVouchParams {
        machine, client_id, ..
    } = params;
    let peer = match links.lookup(&machine) {
        Ok(Some(peer)) => peer,
        Ok(None) => return Err(not_linked(NotLinked(machine))),
        // The links are not read yet, as when the daemon just started.
        Err(_) => {
            let state = LinkState::Connecting;
            return Err(refused(VouchRefusal::Unavailable { state }, &machine));
        }
    };
    let device = match source {
        Source::Socket(name) => {
            off_workers(|| reachable_store().map(drop)).await??;
            name.to_owned()
        }
        Source::Bridge => direct_device(links, &peer.name, client_id.clone()).await?,
    };
    let unavailable = || {
        let state = links.view(&peer.id).state;
        refused(VouchRefusal::Unavailable { state }, &peer.name)
    };
    let link = match vouch_peer(links, &peer.id) {
        Ok(link) => link,
        Err(Unasked::NotLinked) => return Err(not_linked(NotLinked(machine))),
        Err(Unasked::Refused(why)) => return Err(refused(why, &peer.name)),
    };
    let asked = MeshDeviceMintParams::new(client_id.clone(), &device);
    let pairing = match supervisor::ask::<MeshDeviceMint>(&link.client, &asked).await {
        None => Err(refused(VouchRefusal::NoAnswer, &peer.name)),
        Some(Ok(pairing)) if pairing.machine.id == peer.id => Ok(pairing),
        Some(Ok(pairing)) => Err(RpcError::new(
            ErrorCode::InternalError,
            format!(
                "{} answered as another machine, {} ({}); nothing was paired",
                peer.name, pairing.machine.name, pairing.machine.id
            ),
        )),
        Some(Err(ClientError::Rpc { error, .. })) => Err(far_refusal(error, &peer.name)),
        Some(Err(_)) => Err(unavailable()),
    }?;
    keep_vouched_to(source, client_id, &pairing.machine).await?;
    Ok(Vouched { device, pairing })
}

/// What linked machine `machine` refusing a mint with `error` tells the
/// client: its refusal, worded here when this rho knows the reason, or
/// update rho there when it does not know the call.
fn far_refusal(error: RpcError, machine: &str) -> RpcError {
    match far_reason(&error) {
        // A reason a later rho there gives keeps its own words.
        Some(VouchRefusal::Unknown) | None => RpcError {
            message: format!("{machine}: {}", error.message),
            ..error
        },
        Some(why) => refused(why, machine),
    }
}

/// [`ErrorCode::VouchRefused`] for `why`, about vouching to `machine`,
/// saying what a person does about it.
fn refused(why: VouchRefusal, machine: &str) -> RpcError {
    let message = match &why {
        VouchRefusal::NotAccepted => format!(
            "{machine} doesn't accept devices vouched for by linked machines; pair directly on {machine}"
        ),
        VouchRefusal::GrantLowered => format!(
            "{machine} lets this machine do less than a new link may, so it takes no device this machine vouches for; pair directly on {machine}"
        ),
        VouchRefusal::UnknownClient => "no device paired with this machine sent that client id; pair it here first, with a client that sends one".to_owned(),
        VouchRefusal::VouchedDevice { vouched_by } => format!(
            "the device was vouched for to this machine by machine {vouched_by}, so this machine doesn't vouch for it; pair directly on {machine}"
        ),
        VouchRefusal::NotALink => format!(
            "only a linked machine's own connection asks {machine} to mint a code for a device it vouches for"
        ),
        VouchRefusal::NeedsUpdate => format!(
            "{machine}'s rho doesn't take vouched devices; update rho on {machine}"
        ),
        VouchRefusal::Unavailable { state } => match state {
            LinkState::Asleep { .. } => format!("{machine} is asleep; retry once it wakes"),
            LinkState::NeedsUpdate { .. } => format!(
                "{machine}'s rho can't keep a link with this machine; update rho on {machine}"
            ),
            LinkState::Unlinked { .. } => {
                format!("{machine} unlinked this machine; pair directly on {machine}")
            }
            _ => format!("{machine} is not connected now; retry once it is online"),
        },
        VouchRefusal::NotReachable => {
            format!("other machines can't reach {machine}; run `rho machines pair` there")
        }
        VouchRefusal::NoAnswer => no_answer(machine, TELL_TIMEOUT),
        _ => format!("{machine} refused the vouch"),
    };
    vouch_refused(why, message)
}

#[cfg(test)]
#[path = "vouch_tests.rs"]
mod tests;
