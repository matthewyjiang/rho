//! A person's frontend reading git repositories on the daemon's machine
//! ([`GIT_REPOS`], [`GIT_DIFF`]) and cloning one there ([`GIT_CLONE`]), as
//! rho-ui's scripts did over ssh. A daemon that serves them names
//! [`super::DaemonFeature::HostGit`].
//!
//! They are host calls ([`super::host`]): each needs
//! [`super::ClientCapability::Answer`], runs `git` with the daemon's
//! permissions and the login environment of [`super::HOST_INFO`], never
//! prompting, and the daemon logs it with the folders and URL it names, a
//! URL's credentials left out. Folders are absolute; a relative one gets
//! [`crate::ErrorCode::InvalidParams`], or from [`GIT_REPOS`] its own
//! [`GitFolder::error`]. A path git names that is not UTF-8 cannot travel in
//! a [`HostPath`], so the calls answer as if git could not read that
//! repository.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{GitHead, HostPath, HostStreamId};

/// What each of some folders is: the repository it is in and its project
/// icon.
pub const GIT_REPOS: &str = "rho/git/repos";
/// Stream a repository's uncommitted changes as one unified patch.
pub const GIT_DIFF: &str = "rho/git/diff";
/// Clone a repository into a folder, or find it cloned there already.
pub const GIT_CLONE: &str = "rho/git/clone";

/// Params of [`GIT_REPOS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GitReposParams {
    /// The folders to look at.
    pub folders: Vec<HostPath>,
    /// Files that may be a project's icon, relative to its project folder
    /// and joined by `/`, in the order to look for them.
    pub icon_candidates: Vec<String>,
}

impl GitReposParams {
    pub fn new(folders: Vec<HostPath>, icon_candidates: Vec<String>) -> Self {
        Self {
            folders,
            icon_candidates,
        }
    }
}

/// Result of [`GIT_REPOS`]. Protocol minors may add fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GitReposResponse {
    /// One for each folder asked, in the same order.
    pub folders: Vec<GitFolder>,
}

impl GitReposResponse {
    pub fn new(folders: Vec<GitFolder>) -> Self {
        Self { folders }
    }
}

/// What one folder is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GitFolder {
    /// The repository it is in; absent outside one, as for a folder that
    /// is gone or one git cannot read, and with an `error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<GitRepo>,
    /// The project it belongs to: the main checkout of its repository, a
    /// linked worktree's included, or the worktree itself for a bare
    /// repository's; outside a repository the folder with its symlinks
    /// resolved, as [`super::FS_LOOK`] resolves it, or as asked when it
    /// cannot be or with an `error`.
    pub project: HostPath,
    /// The first of the icon candidates that is a file in `project`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<GitIcon>,
    /// Why the daemon could not look at this folder, for people, as for one
    /// that is not absolute on its machine; the other folders answer all
    /// the same. Absent for a folder that is gone or one git cannot read. A
    /// daemon before rho 3.28 never sends it: it refuses the whole call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// For a folder in no repository, the repositories it holds up to two
    /// folders below `project`, such as `<project>/<repo>` and
    /// `<project>/src/<repo>`, most recently used first. Hidden folders and
    /// symlinks are passed over, and a repository's own folders are not
    /// searched. A client asks [`GIT_DIFF`] of each for its changes. Absent
    /// otherwise, and from a daemon before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<FolderRepo>,
    /// Whether the daemon's search for `repos` stopped at its time limit,
    /// as for a folder on a disk that stopped answering: `repos` holds
    /// those found by then, and there may be more. Absent otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repos_cut_short: bool,
}

/// One repository a folder in none holds, in [`GitFolder::repos`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FolderRepo {
    /// Its folder, absolute, under the [`GitFolder::project`] that holds
    /// it, as [`super::RepoPullRequest::folder`] names it.
    pub folder: HostPath,
}

impl FolderRepo {
    pub fn new(folder: HostPath) -> Self {
        Self { folder }
    }
}

impl GitFolder {
    pub fn new(repo: Option<GitRepo>, project: HostPath, icon: Option<GitIcon>) -> Self {
        Self {
            repo,
            project,
            icon,
            error: None,
            repos: Vec::new(),
            repos_cut_short: false,
        }
    }

    /// It, with the repositories the folder holds, and whether their
    /// search was cut short.
    #[must_use]
    pub fn with_repos(self, repos: Vec<FolderRepo>, repos_cut_short: bool) -> Self {
        Self {
            repos,
            repos_cut_short,
            ..self
        }
    }

    /// The answer for `folder`, as asked, that the daemon could not look at
    /// for the reason `error` gives people.
    pub fn failed(folder: HostPath, error: impl Into<String>) -> Self {
        Self {
            repo: None,
            project: folder,
            icon: None,
            error: Some(error.into()),
            repos: Vec::new(),
            repos_cut_short: false,
        }
    }
}

/// The repository a folder is in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GitRepo {
    /// What `HEAD` names; absent when git can read none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<GitHead>,
    /// The `origin` remote's URL as configured, without `insteadOf`
    /// rewrites.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_url: Option<String>,
}

impl GitRepo {
    pub fn new(head: Option<GitHead>, origin_url: Option<String>) -> Self {
        Self { head, origin_url }
    }
}

/// A project's icon file, which a client reads with [`super::FS_READ`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GitIcon {
    /// Which candidate, as asked.
    pub file: String,
    /// Its size, through any symlink.
    pub size: u64,
    /// When it last changed, in nanoseconds since the Unix epoch, where
    /// the machine says. With `size`, the same stamp [`super::FS_READ`]
    /// answers, so a client skips reading an icon it holds again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_ns: Option<u64>,
}

impl GitIcon {
    pub fn new(file: impl Into<String>, size: u64, modified_ns: Option<u64>) -> Self {
        Self {
            file: file.into(),
            size,
            modified_ns,
        }
    }
}

/// The most bytes of patch [`GIT_DIFF`] streams; a request asking for
/// more gets [`crate::ErrorCode::InvalidParams`] naming both.
//
// The daemon holds one file's patch until it knows the patch fits, so this
// bounds what one diff holds. rho-ui asks for 8 MiB: in a debug build an
// 8 MiB patch of 363 new Rust files parsed in 79 ms and drew in 26 ms
// (rho-ui diff.rs `PATCH_LIMIT`); 32 MiB leaves it room four times over.
pub const GIT_DIFF_MAX_BYTES: u64 = 32 << 20;

/// Params of [`GIT_DIFF`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GitDiffParams {
    /// A folder in the repository.
    pub folder: HostPath,
    /// The most bytes of patch to stream, at most [`GIT_DIFF_MAX_BYTES`]:
    /// past it, the stream holds the leading whole files' patches that fit
    /// and ends [`super::HostStreamEnd::Truncated`].
    pub limit: u64,
}

impl GitDiffParams {
    pub fn new(folder: HostPath, limit: u64) -> Self {
        Self { folder, limit }
    }
}

/// Result of [`GIT_DIFF`]. Protocol minors may add outcomes, none of which
/// carries a stream a client did not ask for: one that reads it as
/// `Unknown` could not close it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum GitDiff {
    /// The folder is in no repository, is gone, or git is missing.
    NotRepo,
    /// The patch streams: the changes to tracked files, staged or not,
    /// against `HEAD` (every file before the first commit), then each
    /// untracked file git does not ignore as a new one. Paths are relative
    /// to `top`; the bytes are git's, untouched.
    Patch {
        /// The top of the work tree.
        top: HostPath,
        stream: HostStreamId,
    },
    /// An outcome a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`GIT_CLONE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GitCloneParams {
    /// The repository to clone.
    pub url: String,
    /// The folder to clone into, made with its parents if it is not there.
    pub folder: HostPath,
    /// The clone's folder name in `folder`: one path part, not `.` or `..`;
    /// another gets [`crate::ErrorCode::InvalidParams`].
    pub name: String,
}

impl GitCloneParams {
    pub fn new(url: impl Into<String>, folder: HostPath, name: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            folder,
            name: name.into(),
        }
    }
}

/// Result of [`GIT_CLONE`]: where the clone is, known before git starts.
/// Protocol minors may add fields, none of which carries a stream a client
/// did not ask for, since one that does not know it could not close it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GitCloneResponse {
    /// `name` in `folder`, `folder`'s symlinks resolved.
    pub path: HostPath,
    /// Present while git clones: what git says as it goes, ending
    /// [`super::HostStreamEnd::Done`] once the clone is whole, or
    /// [`super::HostStreamEnd::Failed`] with git's words. Closing it stops
    /// the clone. A clone that stops or fails leaves nothing at `path`,
    /// which the daemon made for it, so asking again starts over. Absent
    /// when `path` already held a clone of `url` with a
    /// commit, which the client takes as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<HostStreamId>,
}

impl GitCloneResponse {
    pub fn new(path: HostPath, progress: Option<HostStreamId>) -> Self {
        Self { path, progress }
    }
}
