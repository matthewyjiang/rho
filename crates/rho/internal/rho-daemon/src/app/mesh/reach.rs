//! What session control reaches other machines with, which only the daemon
//! that keeps the links has (`docs/mesh.md`): its own identity, its live
//! links ([`Links`]), the sessions its sessions started on other machines
//! ([`RemoteChildren`]), the check of a peer conversation's hops where a
//! prompt is sent ([`RemoteHops`]), the mode the sessions a session starts
//! there are held to ([`ChildModes`]), and how its sessions' turns and
//! theirs tell each other how they ended: the notices this machine owes
//! ([`Outbox`]) and was told ([`Received`]), and the turns there its
//! sessions expect to hear of ([`ExpectedTurns`]). The daemon hands it over
//! once, as it starts ([`MeshReach::serve`]); session control then routes
//! each call to this machine or over a link (`session_control::router`),
//! and the daemon's sessions hand their notices for other machines over. A
//! process with no daemon of its own, as `rho mcp serve` is, reaches no
//! other machine itself: the daemon runs its calls
//! (`rho/session_control/act`), with this.

use std::sync::{Arc, OnceLock};

use futures_util::future::BoxFuture;
use rho_protocol::{SessionAddress, SessionId};

use super::{
    children::RemoteChildren, expected::ExpectedTurns, identity::ThisMachine, outbox::Outbox,
    received::Received, supervisor::Links,
};
use rho_other_agents::permission::PermissionMode;

/// The daemon's reach into its linked machines, for session control.
#[derive(Clone)]
pub(crate) struct MeshReach {
    pub(crate) this: ThisMachine,
    pub(crate) links: Links,
    pub(crate) children: RemoteChildren,
    pub(crate) hops: Arc<dyn RemoteHops>,
    pub(crate) child_modes: Arc<dyn ChildModes>,
    pub(crate) outbox: Outbox,
    pub(crate) received: Received,
    pub(crate) expected: ExpectedTurns,
}

/// The tripwire on peer conversations across machines, checked where a
/// prompt is sent (see `daemon_host::sessions::peer_hops`).
///
/// An implementor holds the daemon's sessions: it refuses a prompt from one
/// of them to another machine's session past the sending session's hop
/// budget, and counts it once that machine took it.
pub(crate) trait RemoteHops: Send + Sync {
    /// Checks the prompt session `from`, of this daemon, sends `to`:
    /// refused past the budget, with the refusal's text; else what counts
    /// it once sent, or `None` for a prompt that is no hop.
    fn check(&self, from: &SessionId, to: &SessionAddress) -> Result<Option<HopCount>, String>;
}

/// Counts a hop [`RemoteHops::check`] allowed, once its prompt was taken.
pub(crate) type HopCount = Box<dyn FnOnce() + Send>;

/// The permission mode chosen for the sessions a session starts, which goes
/// with a start on a linked machine as an upper limit.
///
/// An implementor holds the daemon's sessions and resolves the choice as it
/// does for a start on this machine.
pub(crate) trait ChildModes: Send + Sync {
    /// The mode in force now for what session `starter`, of this daemon,
    /// starts: its own or an inherited one, `None` when none is chosen. An
    /// error, with its text, when the starter is gone or its choice cannot
    /// be read.
    fn chosen<'a>(
        &'a self,
        starter: &'a SessionId,
    ) -> BoxFuture<'a, Result<Option<PermissionMode>, String>>;
}

/// The daemon's reach, once it handed it over.
static REACH: OnceLock<MeshReach> = OnceLock::new();

impl MeshReach {
    /// Hands session control this daemon's reach. One daemon per process;
    /// a second one, as in tests, keeps the first's.
    pub(crate) fn serve(self) {
        let _ = REACH.set(self);
    }

    /// The daemon's reach, when this process runs a daemon that handed it
    /// over.
    pub(crate) fn get() -> Option<&'static Self> {
        REACH.get()
    }
}
