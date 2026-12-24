//! What an adapter prints when it exits nonzero.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::text::line;
use crate::forge_adapter::{OrLater, Timestamp};

/// What an adapter prints when it exits nonzero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Failure {
    pub error: AdapterError,
}

/// Why an adapter could not answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AdapterError {
    /// rho reads a kind it does not know as `failed`.
    pub kind: OrLater<FailureKind>,
    /// What went wrong, for people, on one line. Never include a token.
    #[serde(deserialize_with = "line")]
    pub message: String,
    /// When the source answers again, for `rate_limited`. Absent when it
    /// does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<Timestamp>,
}

/// What kind of failure it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FailureKind {
    /// The adapter has no sign-in, or the source refused it. Also when the
    /// source hides everything from a stranger behind an empty answer.
    SignedOut,
    /// What `config` names is not there, or the account can't see it.
    NotFound,
    /// The source takes no more calls for now.
    RateLimited,
    /// Anything else.
    Failed,
}
