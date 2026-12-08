//! What two linked machines say to each other over the live link they keep
//! (`rho/mesh/*`): a ping that times how far apart they are, an unlink's
//! word to the other side, and a grant reported to the machine it lets act.
//! Each is called by the linked machine's own connection
//! ([`crate::Caller::bridge_peer`]) and acts on the link to it alone.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::LinkGrant;

/// Answer at once: how a linked machine tells its link is live, and how far
/// apart the two machines are ([`super::LinkState::Online`]'s `rtt_ms`).
/// Any connection may call it.
pub const MESH_PING: &str = "rho/mesh/ping";

/// The linked machine calling unlinked this one: forget it too. Only a
/// linked machine's connection calls it, for the link to itself.
pub const MESH_UNLINKED: &str = "rho/mesh/unlinked";

/// The linked machine calling reports what it lets this one do there, which
/// this one shows as [`super::LinkedMachine::may_there`]. Only a linked
/// machine's connection calls it, for the link to itself.
pub const MESH_GRANT_REPORT: &str = "rho/mesh/grant/report";

/// Params of [`MESH_PING`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshPingParams {}

/// Result of [`MESH_PING`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshPingResponse {}

/// Params of [`MESH_UNLINKED`]: none, as the link is the caller's own.
/// Answered with [`super::MeshUnlinkResponse`], whose `unlinked` is `false`
/// when this machine had already forgotten the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshUnlinkedParams {}

/// Params of [`MESH_GRANT_REPORT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshGrantReportParams {
    /// What the caller lets this machine do there, a [`LinkGrant`]. One
    /// with a field this daemon does not know, as a newer rho's narrowing
    /// field, is kept as not reported, never as the wider grant without it
    /// ([`LinkGrant::from_value_strictly`]).
    #[schemars(with = "LinkGrant")]
    pub grant: Value,
}

impl MeshGrantReportParams {
    /// Reporting that the other machine may do `grant` on the caller.
    pub fn new(grant: &LinkGrant) -> Self {
        Self {
            grant: serde_json::to_value(grant).expect("a grant encodes"),
        }
    }
}

/// Result of [`MESH_GRANT_REPORT`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshGrantReportResponse {}

/// Which of two linked machines opened the connection they keep: either may
/// dial the other, and when both do at once, the one opened by the machine
/// whose daemon id is lower is kept. Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LinkOpener {
    /// The machine answering dialed the other.
    ThisMachine,
    /// The other machine dialed the one answering.
    Peer,
    /// A value a newer daemon names.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
