//! What `diff` answers: what a pull request changes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{answer::null_as_default, CommitId};

/// What `diff` answers. Each file the pull request changes is in `patch`, or
/// in `left_out`, or only counted in `files`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Diff {
    /// The pull request's head commit the changes were read at.
    pub head_oid: CommitId,
    /// How many files the pull request changes, those in `patch` and in
    /// `left_out` included.
    pub files: u32,
    /// The changes since the pull request left its base, in git's patch
    /// format: a `diff --git a/... b/...` line starts each file. Whole files
    /// only, and empty when there are none.
    pub patch: String,
    /// The files that are not in `patch`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<LeftOutFile>>")]
    pub left_out: Vec<LeftOutFile>,
}

/// A file the pull request changes that is not in the patch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LeftOutFile {
    /// Its path in the repository, the new one if it was renamed.
    pub path: String,
    /// How many lines are added in it.
    pub additions: u32,
    /// How many lines are deleted in it.
    pub deletions: u32,
    pub why: LeftOutWhy,
}

/// Why a file is not in the patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LeftOutWhy {
    /// The forge gives no text for it, as for one that is too large, or its
    /// text is not UTF-8, which JSON can't hold.
    NoText,
    /// It doesn't fit in what an adapter may answer.
    Limit,
}
