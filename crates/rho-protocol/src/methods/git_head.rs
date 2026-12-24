//! What a git checkout's `HEAD` names, as host calls that look at
//! checkouts answer it ([`super::FS_LOOK`], [`super::GIT_REPOS`]).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What a git checkout's `HEAD` names. Protocol minors may add kinds.
///
/// Whole names, unlike [`super::BranchLookup::Detached`]'s short commit or
/// [`super::BranchPullRequest::branch`]'s short branch name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum GitHead {
    /// A branch, unborn ones included, by its whole ref, such as
    /// `refs/heads/main`.
    Branch { reference: String },
    /// A commit, by its whole id; a client shortens it to show.
    Detached { commit: String },
    /// A kind a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
