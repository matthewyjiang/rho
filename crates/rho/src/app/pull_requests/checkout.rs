//! What a session's workspace has checked out, asked of `git` when a
//! client lists or shows the session: the branch whose pull request the
//! session shows, and the commit, for an adapter that finds pull requests
//! by commit too. Only a branch whose `origin` is on a host the [`ForgeRegistry`]
//! trusts is looked up: a lookup sends the origin's host the user's sign-in
//! for it.

use std::{
    path::{Path, PathBuf},
    process::{Output, Stdio},
};

use futures_util::{stream, StreamExt as _};
use tokio::process::Command;

use super::{
    model::{BranchId, Head, RepoId},
    registry::ForgeRegistry,
};
use crate::git::output_within;

/// The most workspaces [`resolve_each`] asks `git` about at once.
///
/// Receipt: each workspace takes two `git` commands of 3 to 4 ms
/// (2026-11-23), two more on a host whose adapter goes by commit or hasn't
/// said yet, so a
/// sidebar of 30 sessions resolves in about 30 ms at 8 at a time, against
/// 240 ms one at a time, without starting 60 processes at once. Chosen; a
/// larger list only takes longer.
const RESOLVES_AT_ONCE: usize = 8;

/// The most commits below HEAD a checkout looked up by commit keeps the
/// pull request of ([`Checkout::builds_on`]). Chosen: more than a review
/// gets local commits on top before it is updated.
const BUILDS_ON_AT_MOST: usize = 64;

/// What a workspace has checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Checkout {
    /// Not in a git repository, or `git` did not answer.
    NotGit,
    /// No branch: a commit, abbreviated as `git` abbreviates it. `lookup`
    /// asks for its pull request by commit ([`by_commit`]).
    Detached {
        commit: String,
        lookup: Option<ByCommit>,
    },
    /// A branch of a repository with no `origin`, or one whose `origin` is
    /// on a host the registry does not trust.
    NoForge { branch: String },
    /// The default branch, which has no pull request of its own, of a
    /// repository on a host with an adapter: git says so, as the format has
    /// no word for it. `lookup` asks for the pull request of the commit
    /// it is at ([`by_commit`]).
    DefaultBranch {
        branch: String,
        lookup: Option<ByCommit>,
    },
    /// A branch of the repository `origin` names, on a host the registry
    /// trusts, checked out in `worktree`. Looked up with its commit too
    /// when the host's adapter goes by commit, or hasn't said yet, and then
    /// `builds_on` is as [`ByCommit::builds_on`]; else empty.
    Branch {
        branch: BranchId,
        worktree: Worktree,
        builds_on: Vec<String>,
    },
}

/// A lookup with the commit HEAD is at ([`Head::Commit`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ByCommit {
    pub(crate) branch: BranchId,
    /// The commits below HEAD that `origin`'s default branch doesn't have,
    /// nearest first, up to [`BUILDS_ON_AT_MOST`]: while HEAD's own lookup
    /// finds nothing, the checkout keeps the pull request found for the
    /// nearest of them ([`super::service::State::kept`]).
    pub(crate) builds_on: Vec<String>,
}

/// Whose worktree a session's workspace is: whether the branch it has
/// checked out, and so that branch's pull request, is the session's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Worktree {
    /// One the daemon added for the session alone (#1673) at `added_at`
    /// (unix seconds), whose branch only the session's own work moves.
    Own { added_at: u64 },
    /// Any other, such as a clone other sessions or a person also work in
    /// and switch branches in.
    Shared,
}

impl Checkout {
    /// The branch or commit whose pull request is looked up; `None` when
    /// the checkout is on no branch of a repository on a host the registry
    /// trusts, and has no commit to look up.
    pub(super) fn branch(&self) -> Option<&BranchId> {
        match self {
            Self::Branch { branch, .. } => Some(branch),
            Self::Detached { lookup, .. } | Self::DefaultBranch { lookup, .. } => {
                lookup.as_ref().map(|lookup| &lookup.branch)
            }
            Self::NotGit | Self::NoForge { .. } => None,
        }
    }

    /// The commits below HEAD whose pull request the checkout keeps while
    /// its own lookup finds none ([`ByCommit::builds_on`]).
    pub(super) fn builds_on(&self) -> &[String] {
        match self {
            Self::Branch { builds_on, .. } => builds_on,
            Self::Detached { lookup, .. } | Self::DefaultBranch { lookup, .. } => {
                lookup.as_ref().map_or(&[], |lookup| &lookup.builds_on)
            }
            Self::NotGit | Self::NoForge { .. } => &[],
        }
    }

    /// The host whose adapter it is looked up by commit on, if it is.
    pub(super) fn by_commit_on(&self) -> Option<&str> {
        let branch = self.branch()?;
        branch.head.oid().map(|_| branch.repo.host.as_str())
    }

    /// Drops its commit, once the adapter said it goes by branch: a branch
    /// is looked up by name alone, and a detached head and the default
    /// branch not at all.
    pub(super) fn go_by_branch(&mut self) {
        match self {
            Self::Branch {
                branch, builds_on, ..
            } => {
                if let Head::Commit {
                    branch: Some(name), ..
                } = &mut branch.head
                {
                    branch.head = Head::Branch(std::mem::take(name));
                }
                builds_on.clear();
            }
            Self::Detached { lookup, .. } | Self::DefaultBranch { lookup, .. } => *lookup = None,
            Self::NotGit | Self::NoForge { .. } => {}
        }
    }
}

/// What `workspace`, which is `worktree`, has checked out: `git
/// symbolic-ref --short -q HEAD` names the branch (exit 1 means none, and
/// `rev-parse --short HEAD` names the commit; anything else, no
/// repository), and `origin` its repository, when `forges` trusts its host.
/// On a host whose adapter goes by commit, a branch is looked up with its
/// commit, and so are a detached head and the default branch, which have
/// no pull request of their own, when HEAD has commits `origin`'s default
/// branch doesn't ([`by_commit`]). It asks `git` alone, never an adapter, so
/// one that hangs holds up no list of sessions.
pub(crate) async fn resolve(
    forges: &ForgeRegistry,
    workspace: &Path,
    worktree: Worktree,
) -> Checkout {
    let Some(head) = git(workspace, &["symbolic-ref", "--short", "-q", "HEAD"]).await else {
        return Checkout::NotGit;
    };
    match head.status.code() {
        Some(0) => {}
        Some(1) => {
            let commit = git(workspace, &["rev-parse", "--short", "HEAD"]).await;
            let commit = match commit {
                Some(commit) if commit.status.success() => stdout(&commit),
                Some(_) | None => return Checkout::NotGit,
            };
            let lookup = match origin(forges, workspace).await {
                Some(repo) => by_commit(forges, workspace, &repo, None, true).await,
                None => None,
            };
            return Checkout::Detached { commit, lookup };
        }
        Some(_) | None => return Checkout::NotGit,
    }
    let branch = stdout(&head);
    let repo = match origin(forges, workspace).await {
        Some(repo) if forges.trusts(&repo.host).await => repo,
        Some(_) | None => return Checkout::NoForge { branch },
    };
    if forges.adapter(&repo.host).await.is_some()
        && default_branch(workspace).await.as_ref() == Some(&branch)
    {
        let lookup = by_commit(forges, workspace, &repo, Some(&branch), true).await;
        return Checkout::DefaultBranch { branch, lookup };
    }
    let (branch, builds_on) = match by_commit(forges, workspace, &repo, Some(&branch), false).await
    {
        Some(ByCommit { branch, builds_on }) => (branch, builds_on),
        None => {
            let head = Head::Branch(branch);
            (BranchId { repo, head }, Vec::new())
        }
    };
    Checkout::Branch {
        branch,
        worktree,
        builds_on,
    }
}

/// The default branch of `workspace`'s `origin`, as the clone or a later
/// `git remote set-head` kept it; `None` when neither did.
async fn default_branch(workspace: &Path) -> Option<String> {
    let args = ["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"];
    let output = git(workspace, &args).await?;
    let head = output.status.success().then(|| stdout(&output))?;
    head.strip_prefix("origin/").map(str::to_owned)
}

/// The lookup with its commit of a checkout of `repo` on `branch`, or on
/// none, when the adapter of `repo`'s host goes by commit
/// ([`super::adapter::ExternalForge::goes_by_commit`]). Also a branch the
/// forge doesn't know, such as one never pushed, has a pull request when
/// its commit does. While an adapter hasn't said how it goes, the checkout
/// has its commit too: the read that looks it up asks `describe` first, and
/// drops the commit if the adapter goes by branch
/// ([`Checkout::go_by_branch`]). With `no_pr`, for a detached head or the
/// default branch, which have no pull request of their own, it is looked up
/// only when HEAD is at a commit that `origin`'s default branch doesn't
/// have, as far as git knows. A review cut from such a commit, as some
/// forges make, is found by it. The built-in `gh` is never asked by commit.
async fn by_commit(
    forges: &ForgeRegistry,
    workspace: &Path,
    repo: &RepoId,
    branch: Option<&str>,
    no_pr: bool,
) -> Option<ByCommit> {
    let adapter = forges.adapter(&repo.host).await?;
    // With `no_pr` there is no lookup by name to keep, and without its commit
    // nothing would ask an edited adapter how it goes now.
    let before_edit = if no_pr {
        None
    } else {
        adapter.went_by_commit()
    };
    match adapter.goes_by_commit().or(before_edit) {
        Some(true) | None => {}
        Some(false) => return None,
    }
    let (oid, local) = local_commits(workspace).await?;
    if no_pr && local.is_empty() {
        return None;
    }
    let builds_on = local.into_iter().filter(|commit| *commit != oid).collect();
    let head = Head::Commit {
        oid,
        branch: branch.map(str::to_owned),
    };
    Some(ByCommit {
        branch: BranchId {
            repo: repo.clone(),
            head,
        },
        builds_on,
    })
}

/// The commit HEAD is at, whole, and HEAD with the commits below it that
/// `origin`'s default branch doesn't have, nearest first and
/// [`BUILDS_ON_AT_MOST`] below HEAD at most: none when that branch has
/// HEAD. When the clone keeps no default branch, git can't tell, and every
/// commit counts.
async fn local_commits(workspace: &Path) -> Option<(String, Vec<String>)> {
    let head = git(workspace, &["rev-parse", "--verify", "-q", "HEAD"]).await?;
    let oid = head.status.success().then(|| stdout(&head))?;
    let most = format!("--max-count={}", BUILDS_ON_AT_MOST + 1);
    let args = [
        "rev-list",
        &most,
        &oid,
        "--not",
        "refs/remotes/origin/HEAD",
        "--",
    ];
    let mut listed = git(workspace, &args).await?;
    if !listed.status.success() {
        listed = git(workspace, &["rev-list", &most, &oid, "--"]).await?;
    }
    let local = listed
        .status
        .success()
        .then(|| stdout(&listed).lines().map(str::to_owned).collect())?;
    Some((oid, local))
}

/// What each workspace, which is its worktree, has checked out, in order,
/// [`RESOLVES_AT_ONCE`] at a time.
pub(crate) async fn resolve_each(
    forges: &ForgeRegistry,
    workspaces: Vec<(PathBuf, Worktree)>,
) -> Vec<Checkout> {
    stream::iter(workspaces)
        .map(|(workspace, worktree)| async move { resolve(forges, &workspace, worktree).await })
        .buffered(RESOLVES_AT_ONCE)
        .collect()
        .await
}

/// The repository `workspace`'s `origin` remote names on any forge, if
/// git answers in time, read as the forge `forges` has for its host names
/// repositories.
pub(super) async fn origin(forges: &ForgeRegistry, workspace: &Path) -> Option<RepoId> {
    let output = git(workspace, &["remote", "get-url", "origin"]).await?;
    if !output.status.success() {
        return None;
    }
    let url = std::str::from_utf8(&output.stdout).ok()?;
    let repo = RepoId::from_url(url)?;
    if forges.adapter(&repo.host).await.is_some() {
        return RepoId::from_url_nested(url);
    }
    Some(repo)
}

/// `git -C workspace args`, run with the daemon's own environment within
/// [`crate::git::GIT_DEADLINE`] ([`output_within`]); `None` when it could
/// not start or did not finish in time. Past the deadline a warning names
/// the command and the deadline, and the workspace reads as no repository,
/// or as one with no origin.
async fn git(workspace: &Path, args: &[&str]) -> Option<Output> {
    let mut command = Command::new("git");
    for name in crate::git::LOCATION_ENV {
        command.env_remove(name);
    }
    command
        .arg("-C")
        .arg(workspace)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    output_within(&mut command, workspace).await.ok()
}

/// `output`'s stdout, trimmed.
fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[cfg(test)]
#[path = "checkout_tests.rs"]
mod tests;
