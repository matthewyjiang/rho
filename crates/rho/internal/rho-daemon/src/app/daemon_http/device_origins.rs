//! Where each paired device came from (`docs/mesh.md`, "Vouching for a
//! device"): the client id it sent when it redeemed its code, and the
//! linked machine that vouched for it, if one did. Kept in rho's credential
//! store under an account of its own, `device-origins`, apart from the
//! bridge's tokens ([`super::tokens`]), as push registrations are
//! ([`super::push_registrations`]): a rho that predates it rewrites the
//! tokens and would drop a field it doesn't know. Here it never looks.
//!
//! Each origin is bound to the hash of its device's token secret when it
//! paired. An origin whose device no longer holds that secret, revoked or
//! rotated by any rho since, is no one's: [`DeviceOrigins::live`] leaves it
//! out, and the next pairing prunes it. So a name a later pairing takes
//! never inherits another device's origin, and a pairing saves a device's
//! origin before its token: until the token is saved too, the origin is no
//! one's, and from then on no one finds the device paired without it.
//!
//! A code minted for a vouched device ([`DeviceOrigins::vouched`]) is kept
//! here too, as its SHA-256, until it is redeemed or expires, so the bridge
//! records the device it pairs as vouched for, and by whom, whatever rho
//! rewrites the codes meanwhile. A client revoked everywhere has its codes
//! not yet redeemed taken (`devices::revoke_client`), then their vouches
//! forgotten ([`DeviceOrigins::forget_vouched`]); a code minted vouched
//! whose vouch is gone pairs nothing (`pairing_codes::TakenCode::Vouched`),
//! so none pairs it again, whatever step a failure stopped at.
//!
//! A device paired here directly keeps the linked machines this one
//! vouched for it to ([`DeviceOrigins::vouched_to`]), so its row says
//! where else it is, as far as this machine can tell
//! ([`DeviceOrigin::also_on`]).

use rho_protocol::{DaemonId, DeviceClientId, PairingCode};
use serde::{Deserialize, Serialize};

use super::tokens::DaemonTokenSet;
use crate::app::{
    http_guard::{position_by_secret, sha256_hex},
    mcp_server::token_store::StoredSet,
};

/// Credential-store account for devices' origins.
const ACCOUNT: &str = "device-origins";

/// Cross-process lock file for origin updates. Its own, as push's is: a
/// vouch's change reads the tokens without their lock, and an origin bound
/// to a secret rotated meanwhile is simply not live. A pairing takes this
/// lock while it holds the tokens' (`redeem::redeem`), so nothing takes the
/// tokens' while it holds this one.
const LOCK_FILE: &str = ".rho-device-origins.lock";

/// Every device's origin, and the vouched codes not yet redeemed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DeviceOrigins {
    #[serde(default)]
    origins: Vec<DeviceOrigin>,
    #[serde(default)]
    vouched: Vec<VouchedCode>,
}

impl StoredSet for DeviceOrigins {
    const ACCOUNT: &'static str = ACCOUNT;
    const WHAT: &'static str = "device origins";
    const LOCK_FILE: &'static str = LOCK_FILE;
    const GUARDED: &'static str = "device origins";
}

/// Where one device came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DeviceOrigin {
    /// The device's name, its bridge token's.
    pub(crate) device: String,
    /// The hex SHA-256 of the device's token secret when it paired: the
    /// origin holds only while the device still holds that secret.
    token_sha256: String,
    pub(crate) client_id: DeviceClientId,
    /// The linked machine that vouched for it; none when a person paired
    /// it here directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) vouched_by: Option<DaemonId>,
    /// The linked machines this one vouched for it to, each of which
    /// minted it a code, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    vouched_to: Vec<DaemonId>,
    /// Unix seconds when it paired.
    at: u64,
}

impl DeviceOrigin {
    /// The machines for which `linked` holds that this one knows the
    /// device's client paired with too: the one that vouched for it here,
    /// and each this one vouched for it to.
    pub(crate) fn also_on(&self, linked: impl Fn(&DaemonId) -> bool) -> Vec<DaemonId> {
        let mut also_on: Vec<DaemonId> = Vec::new();
        for machine in self.vouched_by.iter().chain(&self.vouched_to) {
            if linked(machine) && !also_on.contains(machine) {
                also_on.push(machine.clone());
            }
        }
        also_on
    }
}

/// A code minted for a device a linked machine vouched for, not yet
/// redeemed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct VouchedCode {
    /// The hex SHA-256 of the code's secret, as the codes keep it.
    code_sha256: String,
    #[serde(flatten)]
    vouch: Vouch,
    /// Unix seconds; pruned from then, as its code is.
    expires_at: u64,
}

/// Who a vouched code pairs, and who vouched for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Vouch {
    pub(crate) client_id: DeviceClientId,
    pub(crate) vouched_by: DaemonId,
}

/// Where a device being paired comes from: the client id it sent, and the
/// linked machine that vouched for it, if one did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    client_id: DeviceClientId,
    vouched_by: Option<DaemonId>,
}

impl Origin {
    /// A device a person paired here directly.
    pub(crate) fn direct(client_id: DeviceClientId) -> Self {
        Self {
            client_id,
            vouched_by: None,
        }
    }
}

impl From<Vouch> for Origin {
    fn from(vouch: Vouch) -> Self {
        Self {
            client_id: vouch.client_id,
            vouched_by: Some(vouch.vouched_by),
        }
    }
}

/// Why a machine won't vouch for a client: no device paired here directly
/// sent its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NotDirect {
    /// No live device sent it.
    Unknown,
    /// Each live device that sent it was vouched for here; this names the
    /// machine that vouched for the first.
    Vouched(DaemonId),
}

impl DeviceOrigins {
    /// Each origin in `self` that still holds: its device still holds the
    /// token secret it paired with.
    pub(crate) fn live(self, tokens: &DaemonTokenSet) -> Vec<DeviceOrigin> {
        self.origins
            .into_iter()
            .filter(|origin| holds(origin, tokens))
            .collect()
    }

    /// The name of a live device client `client_id` paired here directly,
    /// by a person; why not, otherwise.
    pub(crate) fn direct(
        self,
        tokens: &DaemonTokenSet,
        client_id: &DeviceClientId,
    ) -> Result<String, NotDirect> {
        let mine: Vec<DeviceOrigin> = self
            .live(tokens)
            .into_iter()
            .filter(|origin| origin.client_id == *client_id)
            .collect();
        if let Some(direct) = mine.iter().find(|origin| origin.vouched_by.is_none()) {
            return Ok(direct.device.clone());
        }
        match mine.into_iter().find_map(|origin| origin.vouched_by) {
            Some(by) => Err(NotDirect::Vouched(by)),
            None => Err(NotDirect::Unknown),
        }
    }

    /// Keeps that this machine vouched for client `client_id` to linked
    /// machine `machine`, which minted it a code, on each live device the
    /// client paired here directly: whether one was.
    pub(crate) fn vouched_to(
        &mut self,
        tokens: &DaemonTokenSet,
        client_id: &DeviceClientId,
        machine: &DaemonId,
    ) -> bool {
        let mut kept = false;
        for origin in &mut self.origins {
            if origin.client_id == *client_id
                && origin.vouched_by.is_none()
                && holds(origin, tokens)
            {
                if !origin.vouched_to.contains(machine) {
                    origin.vouched_to.push(machine.clone());
                }
                kept = true;
            }
        }
        kept
    }

    /// The hex SHA-256 of each code vouched for client `client_id` not yet
    /// redeemed, as the codes keep them.
    pub(crate) fn vouched_codes(&self, client_id: &DeviceClientId) -> Vec<String> {
        self.vouched
            .iter()
            .filter(|vouched| vouched.vouch.client_id == *client_id)
            .map(|vouched| vouched.code_sha256.clone())
            .collect()
    }

    /// Forgets the vouch of each code vouched for client `client_id` not
    /// yet redeemed, so none pairs it from now on.
    pub(crate) fn forget_vouched(&mut self, client_id: &DeviceClientId) {
        self.vouched
            .retain(|vouched| vouched.vouch.client_id != *client_id);
    }

    /// Keeps that `code`, good until `expires_at`, pairs a device `vouch`
    /// says, pruning the vouched codes expired at `now`.
    pub(crate) fn vouched(&mut self, code: &PairingCode, vouch: Vouch, expires_at: u64, now: u64) {
        self.prune_vouched(now);
        self.vouched.push(VouchedCode {
            code_sha256: sha256_hex(code.secret()),
            vouch,
            expires_at,
        });
    }

    /// Takes the vouch `code` was minted for, if it was, at `now`: what the
    /// bridge reads as it redeems the code, which dies either way. The
    /// secret is found in constant time, as a code's is.
    pub(crate) fn take_vouch(&mut self, code: &PairingCode, now: u64) -> Option<Vouch> {
        let found =
            position_by_secret(&self.vouched, code.secret(), |vouched| &vouched.code_sha256);
        let taken = found.map(|index| self.vouched.remove(index));
        self.prune_vouched(now);
        taken
            .filter(|taken| now < taken.expires_at)
            .map(|taken| taken.vouch)
    }

    /// Records that device `device`, which paired at `now` with token
    /// secret hash `token_sha256`, came from `origin`. That of a device
    /// that held the name before stays, no one's once the token is saved.
    pub(crate) fn record(&mut self, device: &str, token_sha256: String, origin: Origin, now: u64) {
        let Origin {
            client_id,
            vouched_by,
        } = origin;
        self.origins.push(DeviceOrigin {
            device: device.to_owned(),
            token_sha256,
            client_id,
            vouched_by,
            vouched_to: Vec::new(),
            at: now,
        });
    }

    /// Drops each origin not live in `tokens`, as they are saved: only
    /// under the tokens' lock, or it could drop the origin of a device
    /// whose token is about to be. One who read the tokens before a device
    /// lost its own may still find it, without its origin, once this ran.
    pub(crate) fn prune(&mut self, tokens: &DaemonTokenSet) {
        self.origins.retain(|origin| holds(origin, tokens));
    }

    fn prune_vouched(&mut self, now: u64) {
        self.vouched.retain(|vouched| now < vouched.expires_at);
    }
}

fn holds(origin: &DeviceOrigin, tokens: &DaemonTokenSet) -> bool {
    tokens.secret_hash(&origin.device) == Some(origin.token_sha256.as_str())
}

#[cfg(test)]
#[path = "device_origins_tests.rs"]
mod tests;
