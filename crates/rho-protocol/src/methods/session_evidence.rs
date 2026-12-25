//! What one machine's `sessions` tool asks of another's history:
//! [`SESSION_EVIDENCE`] runs the tool's `search`, or its `read` of an anchor
//! a search gave, on the machine that has the conversations.
//!
//! The daemon answers only the machines linked with it: any other client's
//! call is [`crate::ErrorCode::MethodNotFound`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Search the saved conversations of the daemon's machine, or read a passage
/// a search found, as its own sessions' `sessions` tool does in scope `all`.
///
/// The call is rho's own, between two daemons: what [`arguments`] and
/// [`result`] hold is the tool's and changes with it, so it is no contract
/// for other clients, which have [`super::SESSION_SEARCH`]. A daemon from
/// before this method refuses it to a linked machine with
/// [`crate::ErrorCode::NotForLinkedMachines`].
///
/// [`arguments`]: SessionEvidenceParams::arguments
/// [`result`]: SessionEvidenceResponse::result
pub const SESSION_EVIDENCE: &str = "rho/session/evidence";

/// Params of [`SESSION_EVIDENCE`].
///
/// Unknown fields and unknown arguments are refused: an older daemon must
/// not answer as if it had held to a limit it doesn't know.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SessionEvidenceParams {
    /// The tool call's arguments, its `action` included. Any the tool
    /// doesn't take are [`crate::ErrorCode::InvalidParams`].
    pub arguments: Map<String, Value>,
}

impl SessionEvidenceParams {
    pub fn new(arguments: Map<String, Value>) -> Self {
        Self { arguments }
    }
}

/// Result of [`SESSION_EVIDENCE`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionEvidenceResponse {
    /// The tool's result. The daemon limits its size: a search ends its page
    /// early and says so, and a read over the limit is refused.
    pub result: Value,
}

impl SessionEvidenceResponse {
    pub fn new(result: Value) -> Self {
        Self { result }
    }
}
