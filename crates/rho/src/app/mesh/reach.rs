//! What session control reaches other machines with, which only the daemon
//! that keeps the links has (`docs/mesh.md`): its own identity, its live
//! links ([`Links`]), the sessions its sessions started on other machines
//! ([`RemoteChildren`]), and the check of a peer conversation's hops where
//! a prompt is sent ([`RemoteHops`]). The daemon hands it over once, as it
//! starts ([`MeshReach::serve`]); session control then routes each call to
//! this machine or over a link (`session_control::router`). A process with
//! no daemon of its own, as `rho mcp serve` is, reaches no other machine.

use std::sync::{Arc, OnceLock};

use rho_protocol::{SessionAddress, SessionId};

use super::{children::RemoteChildren, identity::ThisMachine, supervisor::Links};

/// The daemon's reach into its linked machines, for session control.
#[derive(Clone)]
pub(crate) struct MeshReach {
    pub(crate) this: ThisMachine,
    pub(crate) links: Links,
    pub(crate) children: RemoteChildren,
    pub(crate) hops: Arc<dyn RemoteHops>,
}

/// The tripwire on peer conversations across machines, checked where a
/// prompt is sent (see `daemon_host::sessions::peer_hops`).
///
/// An implementor holds the daemon's sessions: it refuses a prompt from one
/// of them to another machine's session past the sending session's hop
/// budget, and counts it once that machine took it.
pub(crate) trait RemoteHops: Send + Sync {
    /// Checks the prompt session `from`, of this daemon, sends `to`, which
    /// `from` started when `started` says so: refused past the budget,
    /// with the refusal's text; else what counts it once sent, or `None`
    /// for a prompt that is no hop.
    fn check(
        &self,
        from: &SessionId,
        to: &SessionAddress,
        started: bool,
    ) -> Result<Option<HopCount>, String>;
}

/// Counts a hop [`RemoteHops::check`] allowed, once its prompt was taken.
pub(crate) type HopCount = Box<dyn FnOnce() + Send>;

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
