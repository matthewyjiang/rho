//! Revoking a device everywhere (`docs/mesh.md`, "Revoking a device
//! everywhere"): a person revokes a client on one machine, by its
//! [`DeviceClientId`], and that machine revokes it on each machine linked
//! with it.
//!
//! [`DEVICE_REVOKE_EVERYWHERE`] owes each linked machine a
//! [`MESH_DEVICE_REVOKE`], then revokes every device of the client on the
//! machine called at once. It sends each machine its revoke over their live
//! link as each is connected, again until that machine answers, across
//! restarts. A linked machine takes a revoke from any machine linked with
//! it, vouching or not: taking access away only narrows what any device
//! may do.
//!
//! [`DEVICE_REVOKES`] lists each client revoked that some machines have
//! yet to revoke, with why for each ([`PendingRevokeState`]), so none is
//! ever silently lost. One
//! owed to a machine unlinked before it answered stays listed, never sent,
//! until a person dismisses it ([`DEVICE_REVOKES_DISMISS`]): that machine
//! may still let the device in.
//!
//! A daemon serves these once it names [`super::DaemonFeature::JoinOnce`],
//! and sends [`MESH_DEVICE_REVOKE`] only to a linked machine whose link
//! hello names it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DaemonId, DaemonIdentity, DeviceClientId, LinkState};

/// Revoke every device of a client on this machine, and on each machine
/// linked with it: a person's call, as revoking is.
pub const DEVICE_REVOKE_EVERYWHERE: &str = "rho/device/revoke_everywhere";

/// List the revokes linked machines have yet to answer: a person's call.
pub const DEVICE_REVOKES: &str = "rho/device/revokes";

/// Dismiss a revoke owed to a machine unlinked before it answered: a
/// person's call.
pub const DEVICE_REVOKES_DISMISS: &str = "rho/device/revokes/dismiss";

/// Revoke every device of a client on this machine, as a linked machine
/// asks: only a linked machine's own connection calls it
/// ([`crate::Caller::bridge_peer`]).
pub const MESH_DEVICE_REVOKE: &str = "rho/mesh/device/revoke";

/// Params of [`DEVICE_REVOKE_EVERYWHERE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceRevokeEverywhereParams {
    /// The client whose devices to revoke, as [`super::Device::client_id`]
    /// lists it. It need not be paired with this machine.
    pub client_id: DeviceClientId,
}

impl DeviceRevokeEverywhereParams {
    /// Revoking client `client_id` everywhere.
    pub fn new(client_id: DeviceClientId) -> Self {
        Self { client_id }
    }
}

/// Result of [`DEVICE_REVOKE_EVERYWHERE`]. Protocol minors may add
/// optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceRevokeEverywhereResponse {
    /// The devices revoked on this machine, by name: none when the client
    /// paired with it under none.
    pub revoked: Vec<String>,
    /// Each linked machine owed the revoke, which revokes the client once
    /// it gets it; [`DEVICE_REVOKES`] lists those yet to.
    pub machines: Vec<DaemonIdentity>,
}

impl DeviceRevokeEverywhereResponse {
    /// `revoked` here, and owed to `machines`.
    pub fn new(revoked: Vec<String>, machines: Vec<DaemonIdentity>) -> Self {
        Self { revoked, machines }
    }
}

/// Params of [`DEVICE_REVOKES`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceRevokesParams {}

/// Result of [`DEVICE_REVOKES`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceRevokesResponse {
    /// Each client revoked everywhere that some machines have yet to
    /// revoke, oldest first.
    pub revokes: Vec<PendingRevoke>,
}

impl DeviceRevokesResponse {
    /// Listing `revokes`.
    pub fn new(revokes: Vec<PendingRevoke>) -> Self {
        Self { revokes }
    }
}

/// A client revoked everywhere that some machines have yet to revoke, as
/// [`super::MeshListResponse::removals`] lists a machine removed. Protocol
/// minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PendingRevoke {
    /// The client revoked.
    pub client_id: DeviceClientId,
    /// What this machine called the client's device when it was revoked,
    /// absent when the client was not paired with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Unix time, in seconds, when it was last revoked here.
    pub at: u64,
    /// Each machine that has yet to revoke it, and why.
    pub pending_on: Vec<RevokePendingOn>,
}

impl PendingRevoke {
    /// Client `client_id`, revoked at `at`, which the machines of
    /// `pending_on` have yet to revoke.
    pub fn new(client_id: DeviceClientId, at: u64, pending_on: Vec<RevokePendingOn>) -> Self {
        Self {
            client_id,
            device: None,
            at,
            pending_on,
        }
    }

    /// The revoke, whose client's device this machine called `device`, if
    /// it was paired here.
    pub fn with_device(self, device: Option<String>) -> Self {
        Self { device, ..self }
    }
}

/// One machine that has yet to revoke a client. Protocol minors may add
/// optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RevokePendingOn {
    /// The machine: its daemon's id, and what this machine calls it, or
    /// called it when it was unlinked.
    pub machine: DaemonIdentity,
    /// Why it has yet to revoke the client.
    pub state: PendingRevokeState,
}

impl RevokePendingOn {
    /// `machine`, which has yet to revoke the client, as `state` says.
    pub fn new(machine: DaemonIdentity, state: PendingRevokeState) -> Self {
        Self { machine, state }
    }
}

/// Why a linked machine has yet to answer a revoke. Protocol minors may
/// add states.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PendingRevokeState {
    /// It is sent once the two are connected, as `link` says they are
    /// now: asleep or unreachable since a time, connecting, or online,
    /// when it is being sent.
    Waiting { link: LinkState },
    /// Its rho does not take a revoke from another machine, as it names no
    /// [`super::DaemonFeature::JoinOnce`] or refused the call as one it
    /// doesn't know; it is sent once it does. Update rho there.
    NeedsUpdate,
    /// It is connected, but refused the last try, as `message` says, as
    /// when its credential store fails, or didn't answer it; it is sent
    /// again after a wait.
    Refused { message: String },
    /// It was unlinked at `since`, in Unix seconds, before it answered, so
    /// it is never sent: revoke the device on that machine directly, then
    /// dismiss this ([`DEVICE_REVOKES_DISMISS`]).
    Unlinked { since: u64 },
    /// A state a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`DEVICE_REVOKES_DISMISS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceRevokesDismissParams {
    /// The client of the revoke, as [`PendingRevoke::client_id`].
    pub client_id: DeviceClientId,
    /// The machine unlinked before it answered, by its daemon's id, as
    /// [`RevokePendingOn::machine`].
    pub machine: DaemonId,
}

impl DeviceRevokesDismissParams {
    /// Dismissing the revoke of `client_id` that `machine` was unlinked
    /// before answering.
    pub fn new(client_id: DeviceClientId, machine: DaemonId) -> Self {
        Self { client_id, machine }
    }
}

/// Result of [`DEVICE_REVOKES_DISMISS`]. Protocol minors may add optional
/// fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DeviceRevokesDismissResponse {
    /// Such a revoke was listed and is no longer. `false` when none was,
    /// or the revoke is still owed: only one listed
    /// [`PendingRevokeState::Unlinked`] is dismissed.
    pub dismissed: bool,
}

impl DeviceRevokesDismissResponse {
    /// The revoke was dismissed.
    pub fn dismissed() -> Self {
        Self { dismissed: true }
    }

    /// No such revoke of an unlinked machine was listed.
    pub fn was_not_listed() -> Self {
        Self { dismissed: false }
    }
}

/// Params of [`MESH_DEVICE_REVOKE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshDeviceRevokeParams {
    /// The client whose devices to revoke.
    pub client_id: DeviceClientId,
}

impl MeshDeviceRevokeParams {
    /// Revoking client `client_id`.
    pub fn new(client_id: DeviceClientId) -> Self {
        Self { client_id }
    }
}

/// Result of [`MESH_DEVICE_REVOKE`]. Protocol minors may add optional
/// fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshDeviceRevokeResponse {
    /// How many of the client's devices it revoked: none when it had none,
    /// as when a revoke is sent again, which is no error.
    pub revoked: u32,
}

impl MeshDeviceRevokeResponse {
    /// `revoked` devices revoked.
    pub fn new(revoked: u32) -> Self {
        Self { revoked }
    }
}
