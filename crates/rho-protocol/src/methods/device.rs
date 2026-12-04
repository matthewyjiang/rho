//! The devices paired with the daemon's WebSocket bridge: `rho/device/*`.
//!
//! Every device that reaches the bridge holds a bearer token of its own. A
//! new device is paired from a client already connected, over ssh or the
//! bridge: [`DEVICE_PAIR`] mints a one-time code and answers it as a
//! version-2 pairing string ([`crate::CodePairing`]), which that client
//! shows as text and as a QR code. The new device redeems the code on the
//! bridge, once and within [`PAIRING_CODE_TTL_SECS`], for a token of its
//! own. [`DEVICE_LIST`] lists the paired devices, and [`DEVICE_REVOKE`]
//! unpairs one. Tokens have no scopes, so any device may revoke any other,
//! its own included.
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

/// List the devices paired with the bridge: one per bridge token.
pub const DEVICE_LIST: &str = "rho/device/list";

/// Unpair a device: delete its token, so it can no longer reach the bridge.
pub const DEVICE_REVOKE: &str = "rho/device/revoke";

/// Params of [`DEVICE_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceListParams {}

/// Result of [`DEVICE_LIST`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceListResponse {
    /// Every paired device, by name.
    pub devices: Vec<Device>,
    /// The caller's own device, when it reached the daemon through the
    /// bridge ([`crate::Caller::bridge_device`]): a client marks it as
    /// "this device". Absent over ssh or from the daemon's machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub this_device: Option<String>,
}

impl DeviceListResponse {
    /// The `devices`, listed for a caller whose own device is
    /// `this_device`.
    pub fn new(devices: Vec<Device>, this_device: Option<String>) -> Self {
        Self {
            devices,
            this_device,
        }
    }
}

/// One device paired with the bridge, which its token stands for. Every
/// device controls the daemon fully, so any may revoke any other.
/// Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Device {
    /// The token's name, which [`DEVICE_REVOKE`] and `rho daemon token`
    /// take.
    pub name: String,
    /// What the device said it runs when it redeemed its code, such as
    /// `ios`. Absent for a token made otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Unix time, in seconds, when the token got its current secret: when
    /// the device redeemed its code, or the token was last rotated. Absent
    /// for a token made by an earlier rho.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_at: Option<u64>,
    /// Unix time, in seconds, when the device last reached the bridge: when
    /// it opened a WebSocket, and about every minute while one stays open.
    /// Absent until it first does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<u64>,
    /// The device has a connection to the daemon open through the bridge
    /// right now.
    pub connected: bool,
}

impl Device {
    /// The device whose token is named `name`, not connected, of which
    /// nothing else is known.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            platform: None,
            paired_at: None,
            last_seen: None,
            connected: false,
        }
    }

    /// The device, which said it runs `platform`.
    pub fn with_platform(self, platform: Option<String>) -> Self {
        Self { platform, ..self }
    }

    /// The device, paired at `paired_at` and last seen at `last_seen`.
    pub fn with_times(self, paired_at: Option<u64>, last_seen: Option<u64>) -> Self {
        Self {
            paired_at,
            last_seen,
            ..self
        }
    }

    /// The device, connected now if `connected`.
    pub fn connected(self, connected: bool) -> Self {
        Self { connected, ..self }
    }
}

/// Params of [`DEVICE_REVOKE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceRevokeParams {
    /// The device's name, as [`DEVICE_LIST`] gives it. The caller's own
    /// device may be named: the daemon answers first, then the bridge
    /// closes its connections.
    pub name: String,
}

impl DeviceRevokeParams {
    /// Revoking the device named `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// Result of [`DEVICE_REVOKE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceRevokeResponse {
    /// A device of that name was paired and is no longer. `false` when none
    /// was, which is no error, so a revoke may be sent again.
    pub revoked: bool,
}

impl DeviceRevokeResponse {
    /// Whether a device was `revoked`.
    pub fn new(revoked: bool) -> Self {
        Self { revoked }
    }
}
