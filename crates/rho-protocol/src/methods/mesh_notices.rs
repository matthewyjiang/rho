//! What a linked machine tells this one of the turns this machine's
//! sessions started there (`rho/mesh/notices`): a turn that ended, a
//! question the starting session may answer, a session that stopped
//! without the report it owed. Each machine keeps the notices it owes
//! another on disk, in order, and pushes them over the live link the two
//! keep; the receiver keeps each before it answers, so a notice is told
//! exactly once across restarts and dropped links.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AnswerStop, InputRequestId};
use crate::SessionId;

/// Takes notices of the caller's sessions for sessions of this machine.
/// Only a linked machine's connection ([`crate::Caller::bridge_peer`])
/// calls it, about its own sessions. The receiver keeps each notice it has
/// not taken before, then answers how far it took them; a notice sent again
/// is answered as taken, and changes nothing.
pub const MESH_NOTICES: &str = "rho/mesh/notices";

/// Params of [`MESH_NOTICES`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshNoticesParams {
    /// The notices, in the order the caller numbered them.
    pub notices: Vec<MeshNotice>,
}

impl MeshNoticesParams {
    /// Sending `notices`.
    pub fn new(notices: Vec<MeshNotice>) -> Self {
        Self { notices }
    }
}

/// Result of [`MESH_NOTICES`]. Protocol minors may add optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshNoticesResponse {
    /// The highest [`MeshNotice::seq`] of the caller's that this machine
    /// has taken: the caller sends none at or below it again.
    pub through: u64,
}

impl MeshNoticesResponse {
    /// Taken through `through`.
    pub fn new(through: u64) -> Self {
        Self { through }
    }
}

/// One notice of a session of the calling machine's, for a session of this
/// one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshNotice {
    /// The notice's number among those the caller sends this machine,
    /// from 1, each higher than the last.
    pub seq: u64,
    /// The session of this machine's it is for: the one whose prompt
    /// started the turn, or that started the session.
    pub to: SessionId,
    /// The calling machine's session it is of.
    pub about: SessionId,
    /// What names that session: its title, else its first message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub event: MeshNoticeEvent,
}

impl MeshNotice {
    /// Notice `seq`, of `event` in the caller's session `about`, `name`d,
    /// for this machine's session `to`.
    pub fn new(
        seq: u64,
        to: SessionId,
        about: SessionId,
        name: Option<String>,
        event: MeshNoticeEvent,
    ) -> Self {
        Self {
            seq,
            to,
            about,
            name,
            event,
        }
    }
}

/// What a notice tells of the session it is of. Protocol minors may add
/// kinds; a receiver keeps one it does not know as [`Self::Unknown`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum MeshNoticeEvent {
    /// The turn completed with this final answer, the model having stopped
    /// as `stop` says. For a session that reports to the session the notice
    /// is for, the answer is the report the turn made, as `report` says.
    Answered {
        answer: String,
        stop: AnswerStop,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<MeshReport>,
    },
    /// The turn completed at its step limit, with this last reply.
    StepLimit { reply: String },
    /// The turn failed.
    Failed { error: String },
    /// The turn was cancelled.
    Cancelled,
    /// The daemon cancelled the turn at the limit its prompt set.
    TimedOut { timeout_ms: u64 },
    /// The daemon stopped before the turn ended, as for a restart.
    Interrupted,
    /// The turn waits for the answer to its question `request`, which asks
    /// `ask`, and the session the notice is for may give it
    /// ([`super::SESSION_ANSWER_QUESTION`] on the calling machine).
    WaitingForInput {
        request: InputRequestId,
        ask: String,
    },
    /// A session that reports to the session the notice is for stopped
    /// without reporting, with nothing left to wake it; its last turn ended
    /// with `answer`.
    Unreported { answer: String },
    /// A session that reports to the session the notice is for stopped, as
    /// its daemon's end unloaded it, while it waited for the answer to the
    /// question it asked without waiting, which asks `ask`.
    StoppedAsking { ask: String },
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What a report says of the reporting session's work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MeshReport {
    /// Its whole task is finished.
    Done,
    /// It can't go on without a decision its starter or a person makes.
    NeedsDecision,
    /// Something it can't fix stops it.
    Blocked,
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
