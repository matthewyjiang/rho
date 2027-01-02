//! Cleaning up session worktrees (#1673): the daemon removes a session's
//! worktree once nothing uses it, it holds no uncommitted or untracked
//! change, and its branch is merged. It keeps the branch. It does the same
//! with the other worktrees in its worktree directory, such as those
//! `rho run --worktree` adds in the foreground, once no process works in
//! one.
//!
//! A person deletes the rest with [`WORKTREE_LIST`], which says what deleting
//! each folder there loses, and [`WORKTREE_DELETE`], which deletes only what
//! that list showed. A daemon serves both once it names
//! [`super::DaemonFeature::WorktreeDelete`].
//!
//! A folder there may hold worktrees of several repositories, each at a path
//! of its own in it. It is one thing: removed, deleted and added back whole.
//! A client that knows no such folder reads its contents and its loss as
//! `Unknown`, and must not offer to delete what it can't say the loss of.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{JobId, SessionId, SessionWorktree};

/// Remove every worktree in the daemon's worktree directory that is safe to
/// remove, and report what it did with each one still on disk. The daemon
/// runs the same pass a minute after it starts and once a day, there
/// skipping worktrees whose session, checkout, or job changed within the
/// last day.
pub const WORKTREE_PRUNE: &str = "rho/worktree/prune";

/// Params of [`WORKTREE_PRUNE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreePruneParams {
    /// Report what would be removed without removing anything.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// Also measure the space each worktree takes
    /// ([`WorktreeReport::bytes`]), which walks every file in it; only a
    /// dry run measures.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub measure: bool,
}

/// Result of [`WORKTREE_PRUNE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreePruneResponse {
    /// Each worktree that was on disk when the pass reached it: the
    /// sessions' in the order the daemon lists jobs, then the others.
    pub worktrees: Vec<WorktreeReport>,
}

/// One worktree, and what [`WORKTREE_PRUNE`] did with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeReport {
    /// The job of the session the worktree was added for; absent for one
    /// no daemon session owns. For that one, `worktree` names the branch
    /// checked out, or the commit when [`Self::detached`], and as its
    /// `origin` the repository's main checkout; for a folder of worktrees,
    /// every branch or commit checked out in it, and the folder all their
    /// main checkouts are in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobId>,
    pub worktree: SessionWorktree,
    /// Whether the worktree has a commit checked out alone, on no branch:
    /// `worktree.branch` names the commit, and removing it keeps no branch.
    /// For a folder of worktrees, whether each of them does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
    pub verdict: WorktreeVerdict,
    /// Whether the worktree is stale, as
    /// [`super::JobSummary::worktree_stale`] says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    /// The bytes of the files in the worktree, each file linked more than
    /// once counted once: about what removing it frees. Only a dry run
    /// asked to [`WorktreePruneParams::measure`] measures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

/// What [`WORKTREE_PRUNE`] found a worktree to be. Only a
/// [`Self::Merged`] or [`Self::MergedFolder`] one is removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeVerdict {
    /// Clean, and its branch is merged into `base`, the current `HEAD` of
    /// the checkout it was added from: removed with its branch kept, or, in
    /// a dry run, would be. A [`WorktreeReport::detached`] one has no branch
    /// to keep: `base` has its changes, but maybe not its commits.
    Merged { base: String },
    /// It is a folder of worktrees, each of which is [`Self::Merged`] into
    /// its own base: removed with their branches kept, or, in a dry run,
    /// would be.
    MergedFolder { worktrees: Vec<MergedWorktree> },
    /// Its session is loaded, or a job in it is under way.
    InUse,
    /// A process works in it, such as a shell or a foreground `rho run
    /// --worktree`.
    Occupied,
    /// No daemon session owns it, and its checkout moved, or a job in it
    /// changed, within the last day, as one a session is still opening in,
    /// or an agent just added, has.
    Recent,
    /// `git worktree lock` locked it, which keeps it until someone unlocks
    /// it.
    Locked,
    /// It holds uncommitted or untracked changes.
    Dirty,
    /// Its branch has commits `base` does not.
    Unmerged { base: String },
    /// Rho could not check or remove it, or can't tell all that removing it
    /// would lose, saying `error`: git failed, it holds another repository,
    /// or rho cannot see which processes work in it on this platform.
    Failed { error: String },
    /// It is a folder of worktrees, and the one at `path` in it keeps it,
    /// for `why`. Others in it may too.
    InWorktree {
        path: PathBuf,
        why: WorktreeInFolderVerdict,
    },
    /// It is a folder of worktrees that holds this many files outside them,
    /// which no commit has.
    LooseFiles { files: u64 },
    /// A verdict a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A worktree of a [`WorktreeVerdict::MergedFolder`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MergedWorktree {
    /// Where it is in the folder.
    pub path: PathBuf,
    /// As [`WorktreeVerdict::Merged`]'s.
    pub base: String,
}

impl MergedWorktree {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, base: impl Into<String>) -> Self {
        Self {
            path,
            base: base.into(),
        }
    }
}

impl WorktreeVerdict {
    /// Whether the pass removes a worktree with this verdict, or in a dry
    /// run would.
    pub fn removes(&self) -> bool {
        match self {
            Self::Merged { .. } | Self::MergedFolder { .. } => true,
            Self::InUse
            | Self::Occupied
            | Self::Recent
            | Self::Locked
            | Self::Dirty
            | Self::Unmerged { .. }
            | Self::Failed { .. }
            | Self::InWorktree { .. }
            | Self::LooseFiles { .. }
            | Self::Unknown => false,
        }
    }
}

/// List every folder in the daemon's worktree directory, with what deleting
/// it loses, or why it can't be deleted. Needs
/// [`super::ClientCapability::Answer`], as [`WORKTREE_DELETE`] does.
pub const WORKTREE_LIST: &str = "rho/worktree/list";

/// Delete folders of the daemon's worktree directory with everything in
/// them, uncommitted work included. A branch is never touched. Deletes a
/// folder only while it is as [`WorktreeToDelete::seen`] says the person saw
/// it. A daemon that deleted a session's worktree adds it back when the
/// session reopens, without the uncommitted changes.
pub const WORKTREE_DELETE: &str = "rho/worktree/delete";

/// Params of [`WORKTREE_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct WorktreeListParams {
    /// Also measure the space each folder takes ([`WorktreeFolder::bytes`]),
    /// which walks every file in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub measure: bool,
    /// Check and list only the folders of these names
    /// ([`WorktreeFolder::name`]); absent, every one. A daemon that doesn't
    /// know this lists every one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<Vec<String>>,
}

impl WorktreeListParams {
    /// Asks for every folder.
    pub fn new(measure: bool) -> Self {
        Self {
            measure,
            names: None,
        }
    }
}

/// Result of [`WORKTREE_LIST`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct WorktreeListResponse {
    /// Every folder directly in the daemon's worktree directory, or those of
    /// [`WorktreeListParams::names`] that are there, by name.
    pub folders: Vec<WorktreeFolder>,
}

impl WorktreeListResponse {
    /// Builds it from each of its fields.
    pub fn new(folders: Vec<WorktreeFolder>) -> Self {
        Self { folders }
    }
}

/// One folder directly in the daemon's worktree directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct WorktreeFolder {
    /// Its name in the worktree directory, which names it to
    /// [`WORKTREE_DELETE`].
    pub name: String,
    /// Its whole path, for showing.
    pub path: PathBuf,
    pub contents: WorktreeContents,
    /// The session the worktree was added for; absent for one no daemon
    /// session owns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// When it was last used, in Unix seconds: when a job in it last
    /// changed or its checkout last moved, whichever is later. Absent when
    /// the daemon can't tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_at: Option<u64>,
    /// The bytes of the files in it, each file linked more than once counted
    /// once: about what deleting it frees. Only a list asked to
    /// [`WorktreeListParams::measure`] measures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// What deleting it loses, or why it can't be deleted.
    pub deletion: WorktreeDeletion,
}

impl WorktreeFolder {
    /// A folder with no session, last use or size, which are set after.
    pub fn new(
        name: String,
        path: PathBuf,
        contents: WorktreeContents,
        deletion: WorktreeDeletion,
    ) -> Self {
        Self {
            name,
            path,
            contents,
            session: None,
            used_at: None,
            bytes: None,
            deletion,
        }
    }
}

/// What a [`WorktreeFolder`] is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeContents {
    /// A git worktree.
    Worktree {
        /// The directory it was added from, as [`SessionWorktree::origin`]
        /// says; for one no session owns, the repository's main checkout.
        origin: PathBuf,
        head: WorktreeHead,
        /// What a [`WORKTREE_PRUNE`] dry run says of it.
        verdict: WorktreeVerdict,
        /// Whether it is stale, as [`super::JobSummary::worktree_stale`]
        /// says.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stale: bool,
    },
    /// A folder that is no git worktree itself and holds some, of one
    /// repository or several.
    Worktrees {
        /// Each of them, by its path.
        worktrees: Vec<WorktreeInFolder>,
        /// What a [`WORKTREE_PRUNE`] dry run says of the folder.
        verdict: WorktreeVerdict,
        /// As [`Self::Worktree`] has it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stale: bool,
    },
    /// Files left where a worktree was: no longer a git worktree.
    Leftover,
    /// Rho couldn't tell what it is, so it can't be deleted.
    /// [`WorktreeRefusal`] says why. Also a kind a newer daemon sends that
    /// this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A git worktree in a folder that holds several
/// ([`WorktreeContents::Worktrees`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct WorktreeInFolder {
    /// Where it is, relative to the folder.
    pub path: PathBuf,
    /// Its repository's main checkout.
    pub origin: PathBuf,
    pub head: WorktreeHead,
    /// What it would be to a [`WORKTREE_PRUNE`] on its own. Absent when
    /// something keeps the folder before each worktree in it is checked,
    /// which the folder's own verdict says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<WorktreeInFolderVerdict>,
}

impl WorktreeInFolder {
    /// Builds it from each of its fields.
    pub fn new(
        path: PathBuf,
        origin: PathBuf,
        head: WorktreeHead,
        verdict: Option<WorktreeInFolderVerdict>,
    ) -> Self {
        Self {
            path,
            origin,
            head,
            verdict,
        }
    }
}

/// What a [`WORKTREE_PRUNE`] finds one worktree of a folder that holds
/// several to be: what of a [`WorktreeVerdict`] is of that one alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeInFolderVerdict {
    /// As [`WorktreeVerdict::Merged`]. It goes only once all of them are.
    Merged { base: String },
    /// As [`WorktreeVerdict::Locked`].
    Locked,
    /// As [`WorktreeVerdict::Dirty`].
    Dirty,
    /// As [`WorktreeVerdict::Unmerged`].
    Unmerged { base: String },
    /// As [`WorktreeVerdict::Failed`].
    Failed { error: String },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl From<WorktreeInFolderVerdict> for WorktreeVerdict {
    /// What a folder that is that worktree would be.
    fn from(verdict: WorktreeInFolderVerdict) -> Self {
        match verdict {
            WorktreeInFolderVerdict::Merged { base } => Self::Merged { base },
            WorktreeInFolderVerdict::Locked => Self::Locked,
            WorktreeInFolderVerdict::Dirty => Self::Dirty,
            WorktreeInFolderVerdict::Unmerged { base } => Self::Unmerged { base },
            WorktreeInFolderVerdict::Failed { error } => Self::Failed { error },
            WorktreeInFolderVerdict::Unknown => Self::Unknown,
        }
    }
}

/// What a worktree has checked out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeHead {
    /// A branch, which a delete keeps with its commits.
    Branch { name: String },
    /// A commit on no branch.
    Detached { commit: String },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whether a [`WorktreeFolder`] can be deleted now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeDeletion {
    /// It can, losing `loss`.
    Allowed {
        loss: WorktreeLoss,
        /// Stands for exactly what the list found in the folder. Opaque: a
        /// client sends it back as [`WorktreeToDelete::seen`].
        seen: String,
    },
    /// It can't.
    Refused { why: WorktreeRefusal },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What deleting a [`WorktreeFolder`] loses, besides the files git ignores.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeLoss {
    Worktree {
        /// Tracked files with uncommitted changes, deleted and renamed ones
        /// included.
        changed: u64,
        /// Files git doesn't track and doesn't ignore.
        untracked: u64,
        /// Commits on no other branch, tag or remote branch. They stay on a
        /// [`WorktreeHead::Branch`], and are lost with a
        /// [`WorktreeHead::Detached`].
        commits: u64,
    },
    /// Every file in it.
    Leftover { files: u64 },
    /// Of a [`WorktreeContents::Worktrees`].
    Worktrees {
        /// What each of them loses, in the order of the contents, then a
        /// [`WorktreeInFolderLoss::Leftover`] for each place where one was
        /// whose repository is gone or away: that one never comes back.
        worktrees: Vec<WorktreeLossInFolder>,
        /// Files outside them, ignored by no repository.
        loose_files: u64,
    },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What deleting a folder loses of one worktree in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct WorktreeLossInFolder {
    /// Its [`WorktreeInFolder::path`].
    pub path: PathBuf,
    pub loss: WorktreeInFolderLoss,
}

impl WorktreeLossInFolder {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, loss: WorktreeInFolderLoss) -> Self {
        Self { path, loss }
    }
}

/// What is lost of one worktree, as [`WorktreeLoss`] counts it for a folder
/// that is that worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeInFolderLoss {
    /// As [`WorktreeLoss::Worktree`].
    Worktree {
        changed: u64,
        untracked: u64,
        commits: u64,
    },
    /// Every file where a worktree was.
    Leftover { files: u64 },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl From<WorktreeInFolderLoss> for WorktreeLoss {
    /// What a folder that is that worktree would lose.
    fn from(loss: WorktreeInFolderLoss) -> Self {
        match loss {
            WorktreeInFolderLoss::Worktree {
                changed,
                untracked,
                commits,
            } => Self::Worktree {
                changed,
                untracked,
                commits,
            },
            WorktreeInFolderLoss::Leftover { files } => Self::Leftover { files },
            WorktreeInFolderLoss::Unknown => Self::Unknown,
        }
    }
}

/// Why a [`WorktreeFolder`] can't be deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeRefusal {
    /// A session in it is loaded, running, or still opening.
    InUse,
    /// A process works in it.
    Occupied,
    /// `git worktree lock` locked it.
    Locked,
    /// It holds another git repository, or a submodule's, whose commits
    /// would go too.
    HoldsRepository {
        /// Where, relative to the folder.
        path: PathBuf,
    },
    /// The name isn't a plain folder directly in the worktree directory: it
    /// is a path, `..`, a symlink, or a file.
    NotOurs,
    /// Git or rho couldn't read it, so rho can't say what would be lost.
    Unreadable { error: String },
    /// It is a folder of worktrees, and the one at `path` in it can't be
    /// deleted, for `why`, whose own paths are relative to that worktree.
    InWorktree {
        path: PathBuf,
        why: WorktreeInFolderRefusal,
    },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Why one worktree of a folder that holds several can't be deleted: what of
/// a [`WorktreeRefusal`] is of that one alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeInFolderRefusal {
    /// As [`WorktreeRefusal::Locked`].
    Locked,
    /// As [`WorktreeRefusal::HoldsRepository`].
    HoldsRepository {
        /// Where, relative to the worktree.
        path: PathBuf,
    },
    /// As [`WorktreeRefusal::Unreadable`].
    Unreadable { error: String },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl From<WorktreeInFolderRefusal> for WorktreeRefusal {
    /// Why a folder that is that worktree couldn't be deleted.
    fn from(why: WorktreeInFolderRefusal) -> Self {
        match why {
            WorktreeInFolderRefusal::Locked => Self::Locked,
            WorktreeInFolderRefusal::HoldsRepository { path } => Self::HoldsRepository { path },
            WorktreeInFolderRefusal::Unreadable { error } => Self::Unreadable { error },
            WorktreeInFolderRefusal::Unknown => Self::Unknown,
        }
    }
}

/// Params of [`WORKTREE_DELETE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct WorktreeDeleteParams {
    pub worktrees: Vec<WorktreeToDelete>,
}

impl WorktreeDeleteParams {
    /// Builds it from each of its fields.
    pub fn new(worktrees: Vec<WorktreeToDelete>) -> Self {
        Self { worktrees }
    }
}

/// One folder a person confirmed deleting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct WorktreeToDelete {
    /// Its [`WorktreeFolder::name`], never a path.
    pub name: String,
    /// The [`WorktreeDeletion::Allowed`] `seen` the person was shown the
    /// loss of.
    pub seen: String,
}

impl WorktreeToDelete {
    /// Builds it from each of its fields.
    pub fn new(name: String, seen: String) -> Self {
        Self { name, seen }
    }
}

/// Result of [`WORKTREE_DELETE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct WorktreeDeleteResponse {
    /// One for each folder asked for, in the order asked.
    pub results: Vec<WorktreeDeleteResult>,
}

impl WorktreeDeleteResponse {
    /// Builds it from each of its fields.
    pub fn new(results: Vec<WorktreeDeleteResult>) -> Self {
        Self { results }
    }
}

/// What [`WORKTREE_DELETE`] did with one folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct WorktreeDeleteResult {
    /// The [`WorktreeToDelete::name`] asked for.
    pub name: String,
    pub outcome: WorktreeDeleteOutcome,
}

impl WorktreeDeleteResult {
    /// Builds it from each of its fields.
    pub fn new(name: String, outcome: WorktreeDeleteOutcome) -> Self {
        Self { name, outcome }
    }
}

/// How deleting one folder went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeDeleteOutcome {
    Deleted,
    /// Nothing is there: it was deleted already.
    Gone,
    /// Not deleted: it is no longer as the person saw it. A client shows
    /// `now` and asks again.
    Changed {
        now: Box<WorktreeFolder>,
    },
    /// Not deleted.
    Refused {
        why: WorktreeRefusal,
    },
    /// Deleting it failed, saying `error`. The folder is still there, unless
    /// `error` says otherwise.
    Failed {
        error: String,
    },
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
