//! What rho writes to an adapter's stdin.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{answer::null_as_default, CommitId, CustomId};

/// What `describe` and `status` read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostRequest {
    /// The forge's host as the person configured it, such as
    /// `git.example.com`.
    pub host: String,
}

impl HostRequest {
    pub fn new(host: impl Into<String>) -> Self {
        Self { host: host.into() }
    }
}

/// What `branch` reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BranchRequest {
    /// The forge's host.
    pub host: String,
    /// The repository the branch is in.
    pub repo: Repo,
    /// The branch, such as `fix/login`. Empty for a detached head, which only
    /// an adapter whose `describe` gives `lookup` `commit` is asked about:
    /// the JSON then has no `branch`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): make forge_adapter::BranchRequest::branch an `Option<String>`, `None` for a detached head.
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "null_as_default"
    )]
    // The schema says what the JSON holds, which is never an empty branch.
    #[schemars(
        with = "Option<String>",
        description = "The branch, such as `fix/login`. Absent only for an adapter whose\n`describe` gives `lookup` `commit`, when the head is detached."
    )]
    pub branch: String,
    /// The commit the checkout's head is at, whole. Sent only to an adapter
    /// whose `describe` gives `lookup` `commit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_oid: Option<CommitId>,
}

impl BranchRequest {
    pub fn new(host: impl Into<String>, repo: Repo, branch: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            repo,
            branch: branch.into(),
            head_oid: None,
        }
    }

    /// The request of a head at `head_oid` on no branch.
    pub fn detached(host: impl Into<String>, repo: Repo, head_oid: CommitId) -> Self {
        Self {
            host: host.into(),
            repo,
            branch: String::new(),
            head_oid: Some(head_oid),
        }
    }

    /// This request, with the commit the head is at.
    #[must_use]
    pub fn at(self, head_oid: CommitId) -> Self {
        Self {
            head_oid: Some(head_oid),
            ..self
        }
    }
}

/// What `summary`, `detail` and `diff` read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PullRequestRequest {
    /// The forge's host.
    pub host: String,
    /// The repository the pull request is in.
    pub repo: Repo,
    /// The pull request's number in its repository.
    pub number: u32,
}

impl PullRequestRequest {
    pub fn new(host: impl Into<String>, repo: Repo, number: u32) -> Self {
        Self {
            host: host.into(),
            repo,
            number,
        }
    }
}

/// What `act` reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ActRequest {
    /// The forge's host.
    pub host: String,
    /// The repository the pull request is in.
    pub repo: Repo,
    /// The pull request's number in its repository.
    pub number: u32,
    pub action: Action,
}

impl ActRequest {
    pub fn new(host: impl Into<String>, repo: Repo, number: u32, action: Action) -> Self {
        Self {
            host: host.into(),
            repo,
            number,
            action,
        }
    }
}

/// A repository on the forge.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Repo {
    /// Everything before the repository's name. It may contain `/`, as for
    /// a GitLab subgroup: `group/subgroup`.
    pub owner: String,
    /// The repository's name, without `.git`.
    pub name: String,
}

impl Repo {
    pub fn new(owner: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            owner: owner.into(),
            name: name.into(),
        }
    }
}

/// One of the repositories a pull request changes, and its head there.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RepoHead {
    pub repo: Repo,
    /// The commit the pull request's branch is at in `repo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_oid: Option<CommitId>,
}

impl RepoHead {
    pub fn new(repo: Repo, head_oid: Option<CommitId>) -> Self {
        Self { repo, head_oid }
    }
}

/// What to do to a pull request. rho asks only for the kinds the adapter's
/// `describe` lists in `actions`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Action {
    /// Comment on it.
    #[non_exhaustive]
    Comment {
        /// The comment, in Markdown.
        body: String,
    },
    /// Mark it ready for review.
    Ready,
    /// Turn it back into a draft.
    Draft,
    /// Merge it, only if its head is still the commit `head_oid`.
    #[non_exhaustive]
    Merge {
        method: MergeMethod,
        /// The commit the person saw, as the adapter's `head_oid` gave it.
        /// Pass it to the forge, so a commit pushed since is never merged.
        /// For a forge that takes none, read the head again right before
        /// merging, and fail if it differs.
        head_oid: CommitId,
        /// For a pull request whose summary lists `repos`, each of them with
        /// the head the person saw there. Pass each to the forge as
        /// `head_oid`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        repos: Vec<RepoHead>,
    },
    /// Do the action of `describe`'s `custom_actions` named `id`. rho asks
    /// only for one `describe` offers.
    #[non_exhaustive]
    Custom {
        id: CustomId,
        /// The commit the person saw, for an action that is `pinned`, and
        /// absent for one that isn't. Pass it to the forge as for a merge.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head_oid: Option<CommitId>,
        /// For a pinned action, as for a merge.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        repos: Vec<RepoHead>,
    },
}

impl Action {
    pub fn comment(body: impl Into<String>) -> Self {
        Self::Comment { body: body.into() }
    }

    pub fn merge(method: MergeMethod, head_oid: CommitId) -> Self {
        Self::Merge {
            method,
            head_oid,
            repos: Vec::new(),
        }
    }

    pub fn custom(id: CustomId, head_oid: Option<CommitId>) -> Self {
        Self::Custom {
            id,
            head_oid,
            repos: Vec::new(),
        }
    }

    /// The same action at `head_oid` and the heads of `repos`, for a pull
    /// request that changes several repositories. One that acts at no head,
    /// such as a comment or an unpinned custom action, stays as it is.
    #[must_use]
    pub fn at_heads(self, head_oid: CommitId, repos: Vec<RepoHead>) -> Self {
        match self {
            Self::Merge { method, .. } => Self::Merge {
                method,
                head_oid,
                repos,
            },
            Self::Custom {
                id,
                head_oid: Some(_),
                ..
            } => Self::Custom {
                id,
                head_oid: Some(head_oid),
                repos,
            },
            Self::Comment { .. } | Self::Ready | Self::Draft | Self::Custom { .. } => self,
        }
    }
}

/// A way to merge a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MergeMethod {
    /// With a merge commit.
    Merge,
    /// As one new commit.
    Squash,
    /// By putting its commits on top of the base branch.
    Rebase,
}
