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
//! out, and the next change prunes it. So a name a later pairing takes
//! never inherits another device's origin.
//!
//! A code minted for a vouched device ([`DeviceOrigins::vouched`]) is kept
//! here too, as its SHA-256, until it is redeemed or expires, so the bridge
//! records the device it pairs as vouched for, and by whom, whatever rho
//! rewrites the codes meanwhile.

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
/// change reads the tokens without their lock, and an origin bound to a
/// secret rotated meanwhile is simply not live.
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
    /// Unix seconds when it paired.
    at: u64,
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
    /// secret hash `token_sha256`, came from `origin`, in place of what was
    /// kept of a device of that name, pruning each origin no longer live
    /// in `tokens`.
    pub(crate) fn record(
        &mut self,
        tokens: &DaemonTokenSet,
        device: &str,
        token_sha256: String,
        origin: Origin,
        now: u64,
    ) {
        let Origin {
            client_id,
            vouched_by,
        } = origin;
        self.origins
            .retain(|origin| origin.device != device && holds(origin, tokens));
        self.origins.push(DeviceOrigin {
            device: device.to_owned(),
            token_sha256,
            client_id,
            vouched_by,
            at: now,
        });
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
