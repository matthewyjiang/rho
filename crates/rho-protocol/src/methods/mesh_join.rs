//! Joining a machine once (`docs/mesh.md`, "Linking a new machine with all
//! of them"): a machine linked with one machine links with every machine
//! that one is linked with, and a machine is removed from every machine at
//! once.
//!
//! A person on the new machine, nas, already linked with workstation, calls
//! [`MESH_LINK_ALL`] on nas. nas asks workstation over their link with
//! [`MESH_VOUCH_LINK`], which nas sends only for that call. workstation asks
//! each of its other links, B, with [`MESH_LINK_MINT`] for an ordinary
//! one-time link code that only nas redeems. B mints one only as its own
//! rules for vouches allow ([`super::MESH_ACCEPT_VOUCHED`]): its setting is
//! on and it lets workstation do all a new link may. workstation hands nas
//! the codes, and nas redeems each directly with B, as [`super::MESH_LINK`]
//! redeems any, so each new link is made whole or not at all, with what a
//! new link may do on both sides. B answers a mint only to a linked
//! machine's own connection and passes none on, so a vouch never chains.
//! Each machine that made no link says why, as a [`VouchRefusal`].
//!
//! [`MESH_REMOVE_EVERYWHERE`] unlinks a machine here and tells each machine
//! linked with this one to unlink it too, with [`MESH_UNLINK_PEER`], which
//! each honours from any linked machine, as removing access is the safe
//! direction. A machine that is not connected is told once it is, and
//! [`super::MeshListResponse::removals`] lists what it has not taken yet.
//!
//! A daemon serves these once it names [`super::DaemonFeature::JoinOnce`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DaemonId, DaemonIdentity, LinkedMachine, MeshLinkCodeResponse, VouchRefusal};

/// Link this machine with every machine a linked machine is linked with: a
/// person's call.
pub const MESH_LINK_ALL: &str = "rho/mesh/link_all";

/// Ask the machines this one is linked with for link codes for the calling
/// linked machine: only that machine's own connection calls it, as a
/// person there asked it to ([`MESH_LINK_ALL`]).
pub const MESH_VOUCH_LINK: &str = "rho/mesh/vouch_link";

/// Mint a one-time link code for a machine the calling linked machine
/// vouches for: only that machine's own connection calls it.
pub const MESH_LINK_MINT: &str = "rho/mesh/link/mint";

/// Unlink a machine here and on every machine linked with this one: a
/// person's call.
pub const MESH_REMOVE_EVERYWHERE: &str = "rho/mesh/remove_everywhere";

/// Unlink a machine, which the calling linked machine removed from every
/// machine: only a linked machine's own connection calls it.
pub const MESH_UNLINK_PEER: &str = "rho/mesh/unlink_peer";

/// Params of [`MESH_LINK_ALL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshLinkAllParams {
    /// The linked machine whose links to join, by
    /// [`super::LinkedMachine::name`] or its daemon's id. One not linked
    /// is [`crate::ErrorCode::MachineNotLinked`].
    pub machine: String,
    /// Only these of its links, by daemon id; every one when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Vec<DaemonId>>,
}

impl MeshLinkAllParams {
    /// Linking with every machine `machine` is linked with.
    pub fn new(machine: impl Into<String>) -> Self {
        Self {
            machine: machine.into(),
            only: None,
        }
    }

    /// The call, linking only with `only` of them.
    pub fn with_only(self, only: Vec<DaemonId>) -> Self {
        Self {
            only: Some(only),
            ..self
        }
    }
}

/// Result of [`MESH_LINK_ALL`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshLinkAllResponse {
    /// The linked machine that vouched for this one.
    pub via: DaemonIdentity,
    /// What came of each machine it is linked with, but this one, by its
    /// own name.
    pub machines: Vec<JoinedMachine>,
}

impl MeshLinkAllResponse {
    /// What came of each of `machines`, `via` vouching.
    pub fn new(via: DaemonIdentity, machines: Vec<JoinedMachine>) -> Self {
        Self { via, machines }
    }
}

/// What came of linking with one machine in [`MESH_LINK_ALL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct JoinedMachine {
    /// The machine, as it names itself.
    pub machine: DaemonIdentity,
    /// The link made with it, or why there is none.
    pub outcome: JoinOutcome,
}

impl JoinedMachine {
    /// `outcome`, of linking with `machine`.
    pub fn new(machine: DaemonIdentity, outcome: JoinOutcome) -> Self {
        Self { machine, outcome }
    }
}

/// How linking with one machine in [`MESH_LINK_ALL`] ended. Nothing of a
/// link is made but in [`Self::Linked`]. Protocol minors may add outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum JoinOutcome {
    /// The two are linked now, as [`super::MESH_LIST`] lists `link`.
    Linked { link: Box<LinkedMachine> },
    /// The machine made no link code, as `refusal` says, worded for a
    /// person in `message`: it is linked with this one already
    /// ([`VouchRefusal::AlreadyLinked`]), doesn't accept vouches, needs
    /// rho updated, or is asleep.
    Refused {
        refusal: VouchRefusal,
        message: String,
    },
    /// The machine made a link code, but redeeming it failed, as `message`
    /// says, such as when its bridge can't be reached from here.
    Failed { message: String },
    /// An outcome a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`MESH_VOUCH_LINK`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshVouchLinkParams {
    /// Only these of this machine's links, by daemon id; every one but the
    /// caller when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Vec<DaemonId>>,
}

impl MeshVouchLinkParams {
    /// Asking every one of the answering machine's links but the caller.
    pub fn new() -> Self {
        Self::default()
    }

    /// Asking only the machines `only` names, by daemon id.
    pub fn with_only(self, only: Vec<DaemonId>) -> Self {
        Self {
            only: Some(only),
            ..self
        }
    }
}

/// Result of [`MESH_VOUCH_LINK`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshVouchLinkResponse {
    /// What each machine asked answered.
    pub machines: Vec<VouchedLink>,
}

impl MeshVouchLinkResponse {
    /// The answers of `machines`.
    pub fn new(machines: Vec<VouchedLink>) -> Self {
        Self { machines }
    }
}

/// What one machine answered in [`MESH_VOUCH_LINK`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct VouchedLink {
    /// The machine asked, as it names itself.
    pub machine: DaemonIdentity,
    /// Its link code, or why it made none.
    pub outcome: VouchedLinkOutcome,
}

impl VouchedLink {
    /// What `machine` answered, `outcome`.
    pub fn new(machine: DaemonIdentity, outcome: VouchedLinkOutcome) -> Self {
        Self { machine, outcome }
    }
}

/// What one machine asked in [`MESH_VOUCH_LINK`] answered. Protocol minors
/// may add outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum VouchedLinkOutcome {
    /// Its one-time link code, as [`MESH_LINK_MINT`] answered it, which
    /// the caller redeems with [`super::MESH_LINK`]: a secret until then.
    Minted(MeshLinkCodeResponse),
    /// It made no link code, as `refusal` says, worded for a person in
    /// `message`.
    Refused {
        refusal: VouchRefusal,
        message: String,
    },
    /// Asking it failed otherwise, as `message` says.
    Failed { message: String },
    /// An outcome a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`MESH_LINK_MINT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshLinkMintParams {
    /// The machine the caller vouches for, as it named itself to the
    /// caller: only a machine of its id redeems the code.
    pub machine: DaemonIdentity,
}

impl MeshLinkMintParams {
    /// A link code for `machine`.
    pub fn new(machine: DaemonIdentity) -> Self {
        Self { machine }
    }
}

/// Params of [`MESH_REMOVE_EVERYWHERE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshRemoveEverywhereParams {
    /// The linked machine to remove, by [`super::LinkedMachine::name`] or
    /// its daemon's id. One not linked is
    /// [`crate::ErrorCode::MachineNotLinked`].
    pub machine: String,
}

impl MeshRemoveEverywhereParams {
    /// Removing `machine` from every machine.
    pub fn new(machine: impl Into<String>) -> Self {
        Self {
            machine: machine.into(),
        }
    }
}

/// Result of [`MESH_REMOVE_EVERYWHERE`]. Protocol minors may add optional
/// fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshRemoveEverywhereResponse {
    /// The machine removed, unlinked here now.
    pub removed: DaemonIdentity,
    /// It heard of it over the two machines' live link and forgot this one
    /// too, as [`super::MeshUnlinkResponse::unlinked_there`] says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlinked_there: bool,
    /// Each machine linked with this one, which is to unlink it too, by
    /// what this machine calls it; [`super::MeshListResponse::removals`]
    /// lists those that have not yet.
    pub told: Vec<DaemonIdentity>,
}

impl MeshRemoveEverywhereResponse {
    /// `removed` unlinked here, and to be unlinked on each of `told`.
    pub fn new(removed: DaemonIdentity, told: Vec<DaemonIdentity>) -> Self {
        Self {
            removed,
            unlinked_there: false,
            told,
        }
    }

    /// The answer, the machine removed having forgotten this one too, or
    /// not.
    pub fn with_unlinked_there(self, unlinked_there: bool) -> Self {
        Self {
            unlinked_there,
            ..self
        }
    }
}

/// Params of [`MESH_UNLINK_PEER`]. Its result is a
/// [`super::MeshUnlinkedResponse`]: whether this machine unlinked it now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshUnlinkPeerParams {
    /// The machine the caller removed from every machine, by daemon id.
    pub machine: DaemonId,
    /// How many seconds ago the caller removed it, as of sending. A link
    /// the answering machine made with it since is a new one, which the
    /// removal does not reach. Seconds ago rather than a time, so the two
    /// machines' clocks need not agree.
    pub removed_secs_ago: u64,
}

impl MeshUnlinkPeerParams {
    /// Unlinking `machine`, removed `removed_secs_ago` seconds ago.
    pub fn new(machine: DaemonId, removed_secs_ago: u64) -> Self {
        Self {
            machine,
            removed_secs_ago,
        }
    }
}

/// A machine this one removed from every machine
/// ([`MESH_REMOVE_EVERYWHERE`]), which some linked machines have yet to
/// unlink, as [`super::MeshListResponse::removals`] lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PendingRemoval {
    /// The machine removed, as it named itself.
    pub machine: DaemonIdentity,
    /// The linked machines that have not unlinked it yet, by daemon id, as
    /// [`super::MeshListResponse::machines`] lists each, with its state:
    /// each is told once it is online, and one whose rho does not take it
    /// ([`super::LinkedMachine::vouch_accepted`] absent) once it is
    /// updated.
    pub pending_on: Vec<DaemonId>,
}

impl PendingRemoval {
    /// `machine`, still linked with each of `pending_on`.
    pub fn new(machine: DaemonIdentity, pending_on: Vec<DaemonId>) -> Self {
        Self {
            machine,
            pending_on,
        }
    }
}
