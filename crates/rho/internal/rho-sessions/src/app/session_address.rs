//! How the daemon names a session it keeps track of: a starter, a session
//! that reports to its starter, a question's holder, or the session a
//! notice is of.

use rho_protocol::SessionAddress;
use serde::{Deserialize, Serialize};

/// A session the daemon names: one of its own, by id, or another
/// machine's, by its whole address (see `identity.rs`). A session of this
/// daemon's is always [`Self::Here`], never an address that names the
/// daemon's own id.
///
/// Serialized untagged: one of the daemon's own sessions as its bare id, as
/// job records named sessions before machines could be linked, and another
/// machine's as `{"machine": …, "session": …}`. So a record that names only
/// the daemon's own sessions is the file an older rho wrote and reads, and
/// it keeps naming them after the daemon takes a new id. An older rho
/// skips, and logs, a record that names another machine's session.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Addressed {
    /// One of this daemon's sessions.
    Here(rho_sdk::SessionId),
    /// A session of another machine's.
    There(SessionAddress),
}

impl Addressed {
    /// The session's id, when it is one of this daemon's.
    pub fn local(&self) -> Option<&rho_sdk::SessionId> {
        match self {
            Self::Here(session) => Some(session),
            Self::There(_) => None,
        }
    }

    /// The session's address, when it is another machine's.
    pub fn into_remote(self) -> Option<SessionAddress> {
        match self {
            Self::Here(_) => None,
            Self::There(address) => Some(address),
        }
    }
}

/// Session `session` of this daemon, for tests that name sessions by
/// literal ids.
#[cfg(any(test, feature = "test-support"))]
pub fn here(session: &str) -> Addressed {
    Addressed::Here(rho_sdk::SessionId::from_string(session).expect("a session id"))
}
