//! Joining once (`docs/mesh.md`, "Vouching for a device"): machine A
//! vouches for a person's client to the machines linked with A only
//! while A accepts connections. If A's bridge isn't running before the
//! request to B or before handing out B's code, a client on A's socket
//! gets [`crate::ErrorCode::BridgeNotSetUp`].
//!
//! On A's own socket, including over ssh, the client needs no pairing
//! with A. Older daemons with a running bridge return
//! [`VouchRefusal::UnknownClient`] for an unpaired id. Through A's bridge
//! the client must have paired with A directly, not by vouch.
//!
//! The client drives it, one machine at a time. Connected to A, it
//! calls [`DEVICE_VOUCH`] on A for each machine A's [`super::MESH_LIST`]
//! lists. A asks that machine, B, over their link with
//! [`MESH_DEVICE_MINT`]. B checks its own rules and mints an ordinary
//! one-time pairing code, which A hands the client as B's pairing string
//! ([`VouchedPairing`]). The client redeems it directly at B's bridge
//! ([`crate::PairRequest`]) for a token of B's own: no token passes
//! through A.
//!
//! B accepts a vouch from A only while its setting is on
//! ([`MESH_ACCEPT_VOUCHED`]), as it is by default, and only while it lets A
//! do all that a new link may ([`super::LinkGrant::default`]). A device's
//! token controls B fully, which must not reach past a grant someone on B
//! lowered. B never passes a vouch on. Each refusal is
//! [`crate::ErrorCode::VouchRefused`], whose `data`,
//! a [`VouchRefusal`], says which.
//!
//! A daemon serves these once it names [`super::DaemonFeature::JoinOnce`].

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DaemonId, DaemonIdentity, LinkState};

/// Ask a linked machine for a one-time code that pairs the calling client
/// with it, vouching for the client: a person's call, as pairing is.
pub const DEVICE_VOUCH: &str = "rho/device/vouch";

/// Mint a one-time code that pairs a device the calling linked machine
/// vouches for: only that machine's own connection calls it
/// ([`crate::Caller::bridge_peer`]), never a client's.
pub const MESH_DEVICE_MINT: &str = "rho/mesh/device/mint";

/// Turn on or off whether this machine accepts devices vouched for by the
/// machines linked with it: a person's call.
pub const MESH_ACCEPT_VOUCHED: &str = "rho/mesh/accept_vouched";

/// A stable id a client makes once, at random, and sends each time it
/// redeems a pairing code ([`crate::PairRequest::client_id`]), so each
/// machine it pairs with can tell it is the same client. An identifier,
/// not a secret: 1 to 64 ASCII letters, digits, `-` or `_`, as long as a
/// device's token name may be; a UUID fits.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String")]
pub struct DeviceClientId(String);

/// The longest [`DeviceClientId`].
const CLIENT_ID_MAX: usize = 64;

impl DeviceClientId {
    /// `id`, once it is 1 to 64 ASCII letters, digits, `-` or `_`.
    pub fn new(id: impl Into<String>) -> Result<Self, InvalidClientId> {
        let id = id.into();
        let valid = (1..=CLIENT_ID_MAX).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        if valid {
            Ok(Self(id))
        } else {
            Err(InvalidClientId(id))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DeviceClientId {
    type Error = InvalidClientId;
    fn try_from(id: String) -> Result<Self, Self::Error> {
        Self::new(id)
    }
}

impl From<DeviceClientId> for String {
    fn from(id: DeviceClientId) -> Self {
        id.0
    }
}

impl fmt::Display for DeviceClientId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// An id [`DeviceClientId::new`] refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid client id {0:?}: expected 1 to 64 ASCII letters, digits, '-' or '_'")]
pub struct InvalidClientId(String);

/// Params of [`DEVICE_VOUCH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceVouchParams {
    /// The linked machine to pair with, by [`super::LinkedMachine::name`]
    /// or its daemon's id. One not linked is
    /// [`crate::ErrorCode::MachineNotLinked`].
    pub machine: String,
    /// The id the client will send when redeeming the code. Through the
    /// bridge it must also identify a device paired here directly. On the
    /// daemon's own socket no local pairing is needed.
    pub client_id: DeviceClientId,
}

impl DeviceVouchParams {
    /// Vouching for the client `client_id` to `machine`.
    pub fn new(machine: impl Into<String>, client_id: DeviceClientId) -> Self {
        Self {
            machine: machine.into(),
            client_id,
        }
    }
}

/// Params of [`MESH_DEVICE_MINT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshDeviceMintParams {
    /// The client vouched for, which must send this id when it redeems the
    /// code.
    pub client_id: DeviceClientId,
    /// What the vouching machine calls the device, for this machine's log.
    /// The device names itself when it redeems the code.
    pub label: String,
}

impl MeshDeviceMintParams {
    /// A code for client `client_id`, called `label` by the vouching machine.
    pub fn new(client_id: DeviceClientId, label: impl Into<String>) -> Self {
        Self {
            client_id,
            label: label.into(),
        }
    }
}

/// Result of [`DEVICE_VOUCH`] and [`MESH_DEVICE_MINT`]: a pairing with the
/// machine vouched to. Protocol minors may add optional fields. `Debug`
/// leaves the pairing string out, as it carries the code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct VouchedPairing {
    /// The machine's version-2 pairing string for a device, `rho_pair_2_…`,
    /// as its own [`super::DEVICE_PAIR`] answers one: its bridge's address,
    /// the one-time code and its name. The client redeems it there itself;
    /// it is a secret until then.
    pub pairing: String,
    /// Unix time, in seconds, after which the code is no longer good,
    /// [`super::PAIRING_CODE_TTL_SECS`] after it was minted.
    pub expires_at: u64,
    /// The machine that minted it, which the client keeps it as.
    pub machine: DaemonIdentity,
}

impl VouchedPairing {
    /// The pairing `pairing` with `machine`, good until `expires_at`.
    pub fn new(pairing: impl Into<String>, expires_at: u64, machine: DaemonIdentity) -> Self {
        Self {
            pairing: pairing.into(),
            expires_at,
            machine,
        }
    }
}

impl fmt::Debug for VouchedPairing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VouchedPairing")
            .field("pairing", &"..")
            .field("expires_at", &self.expires_at)
            .field("machine", &self.machine)
            .finish()
    }
}

/// Params of [`MESH_ACCEPT_VOUCHED`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshAcceptVouchedParams {
    /// Whether this machine accepts devices the machines linked with it
    /// vouch for, from now on.
    pub accept: bool,
}

impl MeshAcceptVouchedParams {
    /// Accepting vouched devices, or not.
    pub fn new(accept: bool) -> Self {
        Self { accept }
    }
}

/// Result of [`MESH_ACCEPT_VOUCHED`]. Protocol minors may add optional
/// fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshAcceptVouchedResponse {
    /// Whether this machine accepts vouched devices now, as
    /// [`super::MeshListResponse::vouch_accepted`] lists it.
    pub accept: bool,
}

impl MeshAcceptVouchedResponse {
    /// This machine accepts vouched devices now, or not.
    pub fn new(accept: bool) -> Self {
        Self { accept }
    }
}

/// Why a vouch made no pairing, or no link: the `data` of
/// [`crate::ErrorCode::VouchRefused`], and the reason a machine in
/// [`super::MESH_LINK_ALL`] made no link. A client tells a person to pair
/// or link directly on the machine for [`Self::NotAccepted`] and
/// [`Self::GrantLowered`], to update rho there for [`Self::NeedsUpdate`],
/// and asks again once it is online for [`Self::Unavailable`] and
/// [`Self::NoAnswer`]. Protocol minors may add reasons.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum VouchRefusal {
    /// The machine accepts no vouched device: a person there turned that
    /// off ([`MESH_ACCEPT_VOUCHED`]).
    NotAccepted,
    /// The machine lets the vouching machine do less than a new link may,
    /// so a device it vouches for would get more there than its agents.
    GrantLowered,
    /// Through the bridge, no device paired with the vouching machine sent
    /// that client id: it was paired by a client that sends none, or revoked since.
    UnknownClient,
    /// Through the bridge, the only devices with this id were themselves
    /// vouched for here. `vouched_by` names the first one's origin.
    VouchedDevice { vouched_by: DaemonId },
    /// [`MESH_DEVICE_MINT`] came from a connection other than a linked
    /// machine's own, which mints nothing.
    NotALink,
    /// The machine's rho does not take vouches: it names no
    /// [`super::DaemonFeature::JoinOnce`].
    NeedsUpdate,
    /// The two machines are not connected now, as `state` says.
    Unavailable { state: LinkState },
    /// The machine did not answer within 10 seconds.
    NoAnswer,
    /// The machine is linked with the machine vouched for already
    /// ([`super::MESH_LINK_MINT`]), so it mints no link code for it.
    AlreadyLinked,
    /// The vouching machine listens, but only where no other machine
    /// reaches it, as for MCP clients on it alone.
    NotReachable,
    /// A reason a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl VouchRefusal {
    /// The reason `error` carries, when it is a
    /// [`crate::ErrorCode::VouchRefused`] whose `data` this crate reads.
    pub fn of(error: &crate::RpcError) -> Option<Self> {
        if error.error_code() != Some(crate::ErrorCode::VouchRefused) {
            return None;
        }
        serde_json::from_value(error.data.clone()?).ok()
    }
}

#[cfg(test)]
#[path = "device_join_tests.rs"]
mod tests;
