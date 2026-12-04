//! The devices paired with the daemon's WebSocket bridge: `rho/device/*`.
//!
//! Every device that reaches the bridge holds a bearer token of its own. A
//! new device is paired from a client already connected, over ssh or the
//! bridge: [`DEVICE_PAIR`] mints a one-time code and answers it as a
//! version-2 pairing string ([`crate::CodePairing`]), which that client
//! shows as text and as a QR code. The new device redeems the code on the
//! bridge, once and within [`PAIRING_CODE_TTL_SECS`], for a token of its
//! own.
//!
//! A daemon that serves these names [`super::DaemonFeature::Devices`].
//! They are host calls ([`super::host`]): each needs
//! [`super::ClientCapability::Answer`], as a pairing hands out a credential
//! with the daemon's full control, which a model driving session control
//! must not mint for itself, and the daemon logs who made it. Their answers
//! are never compressed with other messages, as they may hold a secret.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Mint a one-time code that pairs a new device with the bridge.
pub const DEVICE_PAIR: &str = "rho/device/pair";

/// How long a pairing code stays good after [`DEVICE_PAIR`] mints it, in
/// seconds: 10 minutes.
pub const PAIRING_CODE_TTL_SECS: u64 = 600;

/// Params of [`DEVICE_PAIR`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DevicePairParams {
    /// The name the new device's token takes: 1 to 64 ASCII letters,
    /// digits, `-` or `_`, as `rho daemon token` names one. A token of that
    /// name already paired is replaced once the code is redeemed, never
    /// before, so a code nobody redeems unpairs nothing. Absent, the device
    /// names itself when it redeems the code, and a name another device
    /// holds gets a suffix rather than replacing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl DevicePairParams {
    /// A pairing for a device that names itself when it redeems the code.
    pub fn unnamed() -> Self {
        Self::default()
    }

    /// A pairing for the device whose token is named `name`.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: Some(name.into()),
        }
    }
}

/// Result of [`DEVICE_PAIR`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DevicePairResponse {
    /// The version-2 pairing string, `rho_pair_2_…`, which
    /// [`crate::AnyPairing`] reads: the bridge's address, the one-time code
    /// and the machine's name. Show it, as text and as a QR code, only to
    /// the person pairing the device: it is a secret until redeemed.
    pub pairing: String,
    /// Unix time, in seconds, after which the code is no longer good.
    pub expires_at: u64,
}

impl DevicePairResponse {
    /// Builds it from each of its fields.
    pub fn new(pairing: impl Into<String>, expires_at: u64) -> Self {
        Self {
            pairing: pairing.into(),
            expires_at,
        }
    }
}
