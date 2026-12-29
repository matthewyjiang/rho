//! Seen: whether a person has seen a session since its last turn ended,
//! kept by the daemon so every frontend of one daemon says the same
//! sessions are Done. [`SessionSeen`] travels with each session job
//! ([`super::JobSummary::seen`]), so [`super::JOB_CHANGED`] pushes every
//! change to a connection that follows finished jobs too
//! ([`super::FinishedJobs::Include`]), and with each session
//! [`super::SESSION_LIST_DETAILED`] lists; [`SESSION_SEEN`] says a person
//! saw the session. A Done session's job has ended, so a connection that
//! leaves finished jobs out hears none of it, and reads Done from the list.
//!
//! Every time here is unix milliseconds on the daemon's clock, and the
//! daemon stamps each itself, so a frontend compares them whatever its own
//! clock says. Seconds would not do: a person who leaves a session in the
//! second its turn then ends would miss that turn's Done.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::SessionId;

/// Say that a person saw a session: it is on screen in a client they are
/// looking at. A client calls it when it shows the session, when it gets
/// the person's attention back with the session showing, and when a turn
/// of the session ends while it shows, each time and whether or not the
/// session is Done: it also says that the person came back, after which
/// the daemon may push what waits on the session's surfaces again
/// ([`super::JobSummary::waiting`]). A daemon that does not name
/// [`super::DaemonFeature::SessionSeen`] answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_SEEN: &str = "rho/session/seen";

/// When a session's last turn ended and when a person last saw it since,
/// as the daemon keeps them for a session whose turns it ran. Both are
/// absent for a session no turn of which ended under a daemon that kept
/// them, which is never Done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionSeen {
    /// When the session's last turn ended, however it ended, the daemon's
    /// stop or death included. Absent while a turn is under way or queued,
    /// before the first turn ends, and when the turn ended under a daemon
    /// that predates this. A turn of the bot's Rho chat that completed and
    /// told its person nothing leaves the time of an earlier end they have yet
    /// to see.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_ended_at_ms: Option<u64>,
    /// When a person last saw the session after its last turn ended
    /// ([`SESSION_SEEN`]). Absent until one did, and again once the next
    /// turn starts or queues. Seeing a session that is not Done leaves
    /// this as it was: a turn under way when the person looks away is Done
    /// once it ends. The end of a turn of the bot's Rho chat that completed
    /// and told its person nothing counts as seen at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at_ms: Option<u64>,
}

impl SessionSeen {
    /// Builds it from each of its fields.
    pub fn new(turn_ended_at_ms: Option<u64>, seen_at_ms: Option<u64>) -> Self {
        Self {
            turn_ended_at_ms,
            seen_at_ms,
        }
    }

    /// Whether the session is Done: its last turn ended after a person last
    /// saw it, or no one has seen it since. A client may hold Done back
    /// while background work of the session still runs.
    pub fn ended_unseen(self) -> bool {
        self.turn_ended_at_ms
            .is_some_and(|ended| self.seen_at_ms.is_none_or(|seen| ended > seen))
    }
}

/// Params of [`SESSION_SEEN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionSeenParams {
    pub session: SessionId,
}

impl SessionSeenParams {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId) -> Self {
        Self { session }
    }
}

/// Result of [`SESSION_SEEN`]: the session's [`SessionSeen`] after the
/// call, which clients following finished jobs receive with its job in
/// [`super::JOB_CHANGED`] if it changed. A session nothing is saved under,
/// and no job of the daemon runs the turns of, is
/// [`crate::ErrorCode::SessionNotFound`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionSeenResponse {
    #[serde(flatten)]
    pub seen: SessionSeen,
}

impl SessionSeenResponse {
    /// Builds it from each of its fields.
    pub fn new(seen: SessionSeen) -> Self {
        Self { seen }
    }
}

#[cfg(test)]
#[path = "seen_tests.rs"]
mod tests;
