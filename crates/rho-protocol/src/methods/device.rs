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
//! [`DEVICE_PUSH_REGISTER`] registers the caller's own device for push
//! notifications, and [`DEVICE_PUSH_UNREGISTER`] stops them. A client
//! calls them only once the daemon names [`super::DaemonFeature::Push`],
//! when push is set up on its machine: a daemon from before push names
//! [`super::DaemonFeature::Devices`] but not these. The device is always
//! the one whose bridge token opened the connection
//! ([`crate::Caller::bridge_device`]); on a connection the bridge did not
//! open they answer [`crate::ErrorCode::NotABridgeDevice`].
//!
//! A daemon that serves pairing, listing and revoking names
//! [`super::DaemonFeature::Devices`]. One that also names
//! [`super::DaemonFeature::DevicesInBridgeStore`] acts on the credential
//! store the bridge reads its tokens from, so its revoke answers `revoked`
//! only once the bridge no longer has the token, and refuses each as
//! [`crate::ErrorCode::BridgeNotSetUp`] while no bridge has said which
//! store that is.
//! They are host calls ([`super::host`]): each needs
//! [`super::ClientCapability::Answer`], as a pairing hands out a credential
//! with the daemon's full control, which a model driving session control
//! must not mint for itself, and the daemon logs who made it. Their answers
//! are never compressed with other messages, as they may hold a secret.

use std::fmt;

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
/// `Debug` leaves the pairing string out, as it carries the code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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

impl fmt::Debug for DevicePairResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DevicePairResponse")
            .field("pairing", &"..")
            .field("expires_at", &self.expires_at)
            .finish()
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
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove the deprecated Device::with_times, Device::connected, DeviceListResponse::new and DeviceRevokeResponse::new.
    ///
    /// Its positional `Option` does not say what it is at the call site,
    /// and removing it is a major change. Until then, build the answer with
    /// [`Self::listing`] and [`Self::with_this_device`].
    #[deprecated(
        since = "1.13.0",
        note = "use `DeviceListResponse::listing(devices).with_this_device(this_device)`"
    )]
    pub fn new(devices: Vec<Device>, this_device: Option<String>) -> Self {
        Self::listing(devices).with_this_device(this_device)
    }

    /// The `devices`, listed for a caller on no bridge device.
    pub fn listing(devices: Vec<Device>) -> Self {
        Self {
            devices,
            this_device: None,
        }
    }

    /// The list, for a caller whose own device is `this_device`.
    pub fn with_this_device(self, this_device: Option<String>) -> Self {
        Self {
            this_device,
            ..self
        }
    }
}

/// One device paired with the bridge, which its token stands for, or a
/// machine linked with this one ([`DeviceKind::Peer`]). Every app controls
/// the daemon fully, so any may revoke any other; a linked machine controls
/// only sessions, and unlinking it ([`super::MESH_UNLINK`]) removes it.
/// Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Device {
    /// The token's name, which [`DEVICE_REVOKE`] and `rho daemon token`
    /// take; for a linked machine, the name this machine calls it.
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
    /// The device is registered for push notifications
    /// ([`DEVICE_PUSH_REGISTER`]), in this environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<PushEnvironment>,
    /// The device has a connection to the daemon open through the bridge
    /// right now.
    pub connected: bool,
    /// What kind of device holds the token. Absent from a daemon that
    /// predates it, whose devices are all apps.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): make Device::kind required.
    ///
    /// A new required field is a major change, so it is optional until
    /// then; read an absent kind as [`DeviceKind::App`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<DeviceKind>,
    /// The id the client sent when it redeemed its code
    /// ([`crate::PairRequest::client_id`]), which is the same on each
    /// machine it paired with. Absent for a device whose client sends none,
    /// or paired before this daemon kept it: such a device is revoked on
    /// each machine by itself, never everywhere at once
    /// ([`super::DEVICE_REVOKE_EVERYWHERE`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<super::DeviceClientId>,
    /// The linked machine that vouched for the device here
    /// ([`super::DEVICE_VOUCH`]), by its daemon's id; absent for one a
    /// person paired here directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vouched_by: Option<super::DaemonId>,
    /// The machines linked with this one that this one knows the same
    /// client paired with too, by their daemons' ids: the one that vouched
    /// for it here ([`Self::vouched_by`]), and each this one vouched for it
    /// to ([`super::DEVICE_VOUCH`]), which then minted it a code. A machine
    /// a person paired the client with directly is known only there, so
    /// this may leave some out; [`super::DEVICE_REVOKE_EVERYWHERE`] reaches
    /// every linked machine whatever it says. Empty for a device whose
    /// client sends no [`Self::client_id`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_on: Vec<super::DaemonId>,
}

/// What kind of device a [`Device`] is. Protocol minors may add kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DeviceKind {
    /// A person's app, such as rho-ui or the phone app, which controls the
    /// daemon fully.
    App,
    /// Another rho daemon, linked to this one as a machine of the same
    /// person's (see [`super::DaemonFeature::Mesh`]).
    Peer,
    /// A kind a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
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
            push: None,
            connected: false,
            kind: None,
            client_id: None,
            vouched_by: None,
            also_on: Vec::new(),
        }
    }

    /// The device, whose client this machine knows paired with the linked
    /// machines `also_on` too.
    pub fn with_also_on(self, also_on: Vec<super::DaemonId>) -> Self {
        Self { also_on, ..self }
    }

    /// The device, whose client sent `client_id`, if it sent one.
    pub fn with_client_id(self, client_id: Option<super::DeviceClientId>) -> Self {
        Self { client_id, ..self }
    }

    /// The device, which linked machine `vouched_by` vouched for here, if
    /// one did.
    pub fn with_vouched_by(self, vouched_by: Option<super::DaemonId>) -> Self {
        Self { vouched_by, ..self }
    }

    /// The device, which is of `kind`.
    pub fn with_kind(self, kind: DeviceKind) -> Self {
        Self {
            kind: Some(kind),
            ..self
        }
    }

    /// The device, registered for push in `push`, if registered.
    pub fn with_push(self, push: Option<PushEnvironment>) -> Self {
        Self { push, ..self }
    }

    /// The device, which said it runs `platform`.
    pub fn with_platform(self, platform: Option<String>) -> Self {
        Self { platform, ..self }
    }

    /// The device, paired at `paired_at` and last seen at `last_seen`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove the deprecated Device::with_times, Device::connected, DeviceListResponse::new and DeviceRevokeResponse::new.
    ///
    /// Its two times are the same type, so swapping them compiles, and
    /// removing it is a major change. Until then, set them with
    /// [`Self::with_paired_at`] and [`Self::with_last_seen`].
    #[deprecated(
        since = "1.13.0",
        note = "use `Device::with_paired_at` and `Device::with_last_seen`"
    )]
    pub fn with_times(self, paired_at: Option<u64>, last_seen: Option<u64>) -> Self {
        self.with_paired_at(paired_at).with_last_seen(last_seen)
    }

    /// The device, which got its token's current secret at `paired_at`.
    pub fn with_paired_at(self, paired_at: Option<u64>) -> Self {
        Self { paired_at, ..self }
    }

    /// The device, which last reached the bridge at `last_seen`.
    pub fn with_last_seen(self, last_seen: Option<u64>) -> Self {
        Self { last_seen, ..self }
    }

    /// The device, connected now if `connected`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove the deprecated Device::with_times, Device::connected, DeviceListResponse::new and DeviceRevokeResponse::new.
    ///
    /// Its positional `bool` does not say what it is at the call site, and
    /// removing it is a major change. Until then, mark a connected device
    /// with [`Self::connected_now`]; [`Self::new`] is not connected.
    #[deprecated(
        since = "1.13.0",
        note = "use `Device::connected_now` for a connected device"
    )]
    pub fn connected(self, connected: bool) -> Self {
        Self { connected, ..self }
    }

    /// The device, with a connection to the daemon open now.
    pub fn connected_now(self) -> Self {
        Self {
            connected: true,
            ..self
        }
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
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove the deprecated Device::with_times, Device::connected, DeviceListResponse::new and DeviceRevokeResponse::new.
    ///
    /// Its positional `bool` does not say what it is at the call site, and
    /// removing it is a major change. Until then, answer with
    /// [`Self::revoked`] or [`Self::was_not_paired`].
    #[deprecated(
        since = "1.13.0",
        note = "use `DeviceRevokeResponse::revoked` or `DeviceRevokeResponse::was_not_paired`"
    )]
    pub fn new(revoked: bool) -> Self {
        Self { revoked }
    }

    /// A device of that name was paired, and is no longer.
    pub fn revoked() -> Self {
        Self { revoked: true }
    }

    /// No device of that name was paired.
    pub fn was_not_paired() -> Self {
        Self { revoked: false }
    }
}

/// Register the caller's own device for push notifications.
pub const DEVICE_PUSH_REGISTER: &str = "rho/device/push/register";

/// Stop push notifications to the caller's own device.
pub const DEVICE_PUSH_UNREGISTER: &str = "rho/device/push/unregister";

/// Which push service environment a token belongs to: Apple's sandbox for
/// development builds, production for TestFlight and the App Store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PushEnvironment {
    Sandbox,
    Production,
    /// A value a newer client sends that this crate does not know; the
    /// daemon refuses it as [`crate::ErrorCode::InvalidParams`].
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`DEVICE_PUSH_REGISTER`]. The device registered is always the
/// caller's own ([`crate::Caller::bridge_device`]), never one these name.
/// `Debug` leaves the token out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DevicePushRegisterParams {
    /// The push service's token for the device, as the platform gives it
    /// (APNs: the device token's hex): at most 512 ASCII letters, digits,
    /// `-` or `_`, as [`crate::check_push_token`] checks.
    pub token: String,
    /// Which of the push service's environments `token` is for. Not named
    /// `environment`, which every request that carries one holds the
    /// client's environment variables in, and the bridge fills.
    pub push_environment: PushEnvironment,
    /// The device's X25519 public key, 32 bytes, unpadded base64url, which
    /// notifications' content is sealed to ([`crate::PushContent`]). The
    /// device keeps the private key.
    pub key: String,
}

impl DevicePushRegisterParams {
    /// Registering push `token` in `push_environment`, sealed to `key`.
    pub fn new(
        token: impl Into<String>,
        push_environment: PushEnvironment,
        key: impl Into<String>,
    ) -> Self {
        Self {
            token: token.into(),
            push_environment,
            key: key.into(),
        }
    }
}

impl fmt::Debug for DevicePushRegisterParams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DevicePushRegisterParams")
            .field("token", &"..")
            .field("push_environment", &self.push_environment)
            .field("key", &self.key)
            .finish()
    }
}

/// Result of [`DEVICE_PUSH_REGISTER`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DevicePushRegisterResponse {
    /// The caller's device, which the registration is now on.
    pub device: String,
    /// Another device whose registration held the same push token, which
    /// moved to this one: a push token reaches one device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<String>,
}

impl DevicePushRegisterResponse {
    /// Registered on `device`; the token was on no other device.
    pub fn registered(device: impl Into<String>) -> Self {
        Self {
            device: device.into(),
            moved_from: None,
        }
    }

    /// The registration, whose token moved from `moved_from` if another
    /// device held it.
    pub fn with_moved_from(self, moved_from: Option<String>) -> Self {
        Self { moved_from, ..self }
    }
}

/// Params of [`DEVICE_PUSH_UNREGISTER`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DevicePushUnregisterParams {}

/// Result of [`DEVICE_PUSH_UNREGISTER`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DevicePushUnregisterResponse {
    /// The device had a registration, now gone. `false` when it had none,
    /// which is no error.
    pub unregistered: bool,
}

impl DevicePushUnregisterResponse {
    /// The device had a registration, now removed.
    pub fn unregistered() -> Self {
        Self { unregistered: true }
    }

    /// The device had no registration.
    pub fn was_not_registered() -> Self {
        Self {
            unregistered: false,
        }
    }
}

/// Read push's setup on the machine again: internal, for `rho daemon push
/// setup` and `push remove` to tell a running daemon, which then names
/// [`super::DaemonFeature::Push`] from the next hello, or no longer does.
/// No feature names it; a daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`]. Not for frontends.
pub const DEVICE_PUSH_RELOAD: &str = "rho/device/push/reload";

/// Params of [`DEVICE_PUSH_RELOAD`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DevicePushReloadParams {}

/// Result of [`DEVICE_PUSH_RELOAD`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DevicePushReloadResponse {
    /// Push is set up now, as the setup read says.
    pub on: bool,
}

impl DevicePushReloadResponse {
    /// Push is set up now.
    pub fn on() -> Self {
        Self { on: true }
    }

    /// Push is not set up now.
    pub fn off() -> Self {
        Self { on: false }
    }
}

#[cfg(test)]
#[path = "device_tests.rs"]
mod tests;
