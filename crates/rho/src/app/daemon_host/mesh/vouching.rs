//! What vouching for a device ([`super::vouch`]) and for a machine
//! ([`super::join`]) share: reaching a linked machine whose rho takes
//! vouches, reading the reason in its refusal, and the typed error a
//! refusal is. Each caller words the refusal for its own person.

use std::time::Duration;

use rho_protocol::{DaemonFeature, DaemonId, ErrorCode, RpcError, VouchRefusal};

use crate::app::mesh::supervisor::{LinkUnavailable, Links, PeerLink};

/// Why a linked machine can't be asked to vouch or mint now.
pub(super) enum Unasked {
    /// No link to it is kept.
    NotLinked,
    /// It is not connected, or its rho takes no vouches, as the reason
    /// says.
    Refused(VouchRefusal),
}

/// The live link to linked machine `machine`, over `links`, once its link
/// hello names [`DaemonFeature::JoinOnce`].
pub(super) fn vouch_peer(links: &Links, machine: &DaemonId) -> Result<PeerLink, Unasked> {
    let link = match links.link(machine) {
        Ok(link) => link,
        Err(LinkUnavailable::NotLinked(_)) => return Err(Unasked::NotLinked),
        Err(_) => {
            let state = links.view(machine).state;
            return Err(Unasked::Refused(VouchRefusal::Unavailable { state }));
        }
    };
    if !link
        .client
        .daemon_features()
        .contains(&DaemonFeature::JoinOnce)
    {
        return Err(Unasked::Refused(VouchRefusal::NeedsUpdate));
    }
    Ok(link)
}

/// The reason a linked machine's refusal `error` gives, as
/// [`VouchRefusal::Unknown`] when only a later rho knows it, or
/// [`VouchRefusal::NeedsUpdate`] when that machine's rho refuses the call as
/// one from before it would; `None` for any other error.
pub(super) fn far_reason(error: &RpcError) -> Option<VouchRefusal> {
    match VouchRefusal::of(error) {
        Some(why) => Some(why),
        None => matches!(
            error.error_code(),
            Some(ErrorCode::NotForLinkedMachines | ErrorCode::MethodNotFound)
        )
        .then_some(VouchRefusal::NeedsUpdate),
    }
}

/// [`ErrorCode::VouchRefused`] for `why`, saying `message`.
pub(super) fn vouch_refused(why: VouchRefusal, message: String) -> RpcError {
    let error = RpcError::new(ErrorCode::VouchRefused, message);
    match serde_json::to_value(&why) {
        Ok(data) => error.with_data(data),
        Err(_) => error,
    }
}

/// That `machine` did not answer within `waited`, for a person to ask
/// again.
pub(super) fn no_answer(machine: &str, waited: Duration) -> String {
    format!(
        "{machine} did not answer within {} seconds; ask again once it is online",
        waited.as_secs()
    )
}
