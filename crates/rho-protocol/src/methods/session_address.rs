//! The mesh-wide name of a session. A person's rho daemons, one per rho
//! home, can be linked into a mesh of machines; each has a [`DaemonId`],
//! and a session anywhere in the mesh has a [`SessionAddress`]: the daemon
//! that hosts it and its [`SessionId`] there.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DaemonId, SessionId};

/// A session anywhere in the mesh: the daemon that hosts it, and its id
/// there. A session of the daemon a client talks to is one whose `machine`
/// is that daemon's own id ([`super::DaemonIdentity::id`]).
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub struct SessionAddress {
    /// The daemon that hosts the session.
    pub machine: DaemonId,
    /// The session's id on that daemon.
    pub session: SessionId,
}

impl SessionAddress {
    /// Session `session` of the daemon `machine`.
    pub fn new(machine: DaemonId, session: SessionId) -> Self {
        Self { machine, session }
    }
}
