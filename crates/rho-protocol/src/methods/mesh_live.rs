//! What two linked machines say to each other over the live link they keep
//! (`rho/mesh/*`): a ping that times how far apart they are, an unlink's
//! word to the other side, a grant reported to the machine it lets act, and
//! a goodbye before one goes away.
//! Each is called by the linked machine's own connection
//! ([`crate::Caller::bridge_peer`]) and acts on the link to it alone.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AwayReason, LinkGrant};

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

/// The linked machine calling is going away, as `reason` says: this one
/// shows it as [`super::LinkState::Asleep`] from then, whether or not their
/// connection is still up, rather than unreachable, until the two connect
/// again, not counting a connection still being opened as it said it was
/// stopping, or until it still answers 45 seconds later, as after a goodbye
/// that arrived late. Only a linked machine's connection calls it, for the
/// link to itself.
pub const MESH_AWAY: &str = "rho/mesh/away";

/// Params of [`MESH_AWAY`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshAwayParams {
    pub reason: AwayReason,
}

impl MeshAwayParams {
    /// Going away as `reason` says.
    pub fn new(reason: AwayReason) -> Self {
        Self { reason }
    }
}

/// Result of [`MESH_AWAY`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshAwayResponse {}

/// Params of [`MESH_PING`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshPingParams {}

/// Result of [`MESH_PING`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshPingResponse {}

/// Params of [`MESH_UNLINKED`]: none, as the link is the caller's own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshUnlinkedParams {}

/// Result of [`MESH_UNLINKED`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshUnlinkedResponse {
    /// This machine forgot the caller. `false` when it had already, which
    /// is no error, so word of an unlink may be sent again.
    pub unlinked: bool,
}

impl MeshUnlinkedResponse {
    /// The answer: whether this machine forgot the caller now.
    pub fn new(unlinked: bool) -> Self {
        Self { unlinked }
    }
}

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
    /// Whether the caller accepts a device this machine vouches for, which
    /// this one shows as [`super::LinkedMachine::vouch_accepted`]. Absent
    /// from a caller whose rho does not take vouches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vouch_accepted: Option<bool>,
}

impl MeshGrantReportParams {
    /// Reporting that the other machine may do `grant` on the caller.
    pub fn new(grant: &LinkGrant) -> Self {
        Self {
            grant: serde_json::to_value(grant).expect("a grant encodes"),
            vouch_accepted: None,
        }
    }

    /// The report, saying whether the caller accepts a device the other
    /// machine vouches for.
    pub fn with_vouch_accepted(self, accepted: bool) -> Self {
        Self {
            vouch_accepted: Some(accepted),
            ..self
        }
    }
}

/// Result of [`MESH_GRANT_REPORT`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshGrantReportResponse {}
