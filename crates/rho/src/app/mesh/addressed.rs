//! How the daemon names a session it keeps track of: a starter, a session
//! that reports to its starter, a question's holder, or the session a
//! notice is of.

use rho_protocol::SessionAddress;
use serde::{Deserialize, Serialize};

/// Session `session` of the machine called `machine`, as the `sessions`
/// tool and the stamp of a message it sent name it: `<machine>:<id>`.
/// [`split_qualified`] reads it back.
pub(crate) fn qualified(machine: &str, session: &str) -> String {
    format!("{machine}:{session}")
}

/// A [`qualified`] id's machine and id, split at its last `:`; `None` for
/// a bare id. Session ids hold no `:`, so a machine name may.
pub(crate) fn split_qualified(session: &str) -> Option<(&str, &str)> {
    session
        .rsplit_once(':')
        .filter(|(machine, id)| !machine.is_empty() && !id.is_empty())
}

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
pub(crate) enum Addressed {
    /// One of this daemon's sessions.
    Here(rho_sdk::SessionId),
    /// A session of another machine's.
    There(SessionAddress),
}

impl Addressed {
    /// The session's id, when it is one of this daemon's.
    pub(crate) fn local(&self) -> Option<&rho_sdk::SessionId> {
        match self {
            Self::Here(session) => Some(session),
            Self::There(_) => None,
        }
    }

    /// The session's address, when it is another machine's.
    pub(crate) fn into_remote(self) -> Option<SessionAddress> {
        match self {
            Self::Here(_) => None,
            Self::There(address) => Some(address),
        }
    }
}

/// Session `session` of this daemon, for tests that name sessions by
/// literal ids.
#[cfg(test)]
pub(crate) fn here(session: &str) -> Addressed {
    Addressed::Here(rho_sdk::SessionId::from_string(session).expect("a session id"))
}

#[cfg(test)]
#[path = "addressed_tests.rs"]
mod tests;
