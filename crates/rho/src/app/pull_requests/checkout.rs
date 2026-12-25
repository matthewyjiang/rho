//! What a session's workspace has checked out, asked of `git` when a
//! client lists or shows the session: the branch whose pull request the
//! session shows, and the commit, for an adapter that finds pull requests
//! by commit too. Only a branch whose `origin` is on a host the [`ForgeRegistry`]
//! trusts is looked up: a lookup sends the origin's host the user's sign-in
//! for it.
//!
//! A workspace in no repository may hold some, which the daemon host finds
//! (`daemon_host::machine_git::folder_repos`): what each has checked out is
//! looked up as a single one's is, but for a branch that is its `origin`'s
//! default ([`Checkout::Repos`]). It is read from its `.git` files by
//! [`held_by_files`] or, where those could read otherwise or don't say all,
//! by git ([`held_by_git`]).

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::{Output, Stdio},
};

use tokio::{process::Command, sync::oneshot};

use super::{
    model::{BranchId, Head, RepoId},
    registry::ForgeRegistry,
};
use crate::git::{git_may_find_repository, output_within, GIT_DEADLINE};

/// The most workspaces a caller asks `git` about at once with [`resolve`]
/// or [`held_by_git`].
///
/// Receipt: each workspace takes two `git` commands of 3 to 4 ms
/// (2026-11-23), two more on a host whose adapter goes by commit or hasn't
/// said yet, so a sidebar of 30 sessions resolves in about 30 ms at 8 at a
/// time, against 240 ms one at a time, without starting 60 processes at
/// once. Chosen; a larger list only takes longer.
pub(crate) const RESOLVES_AT_ONCE: usize = 8;

/// The most repositories a session follows of those its workspace holds,
/// the most recently used; the rest are counted as left out.
//
// What a sidebar can show under one session. Each followed repository is
// one branch lookup on its forge per period while a client lists the
// session.
pub(crate) const MAX_REPOS: usize = 100;

/// The most commits below HEAD a checkout looked up by commit keeps the
/// pull request of ([`Checkout::builds_on`]). Chosen: more than a review
/// gets local commits on top before it is updated.
const BUILDS_ON_AT_MOST: usize = 64;

/// What a workspace has checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Checkout {
    /// Not in a git repository.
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
    /// In no repository, but holding some: each on a branch other than its
    /// `origin`'s default, or looked up by its commit, of a repository on a
    /// host the registry trusts, most recently used first, at most
    /// [`MAX_REPOS`]; `left_out` counts those past it. In a folder others
    /// share each is [`Worktree::Shared`]: its pull request is shown, never
    /// linked. In a folder of worktrees the daemon added for the session
    /// alone each is its own.
    Repos {
        repos: Vec<HeldRepo>,
        left_out: usize,
    },
}

/// What a look at a workspace found it has checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Looked {
    pub(crate) checkout: Checkout,
    /// How far the look got, when it did not get to the end: `checkout` is
    /// then only what it found, and [`Checkout::NotGit`] when that was
    /// nothing.
    pub(crate) cut_short: Option<CutShort>,
}

/// How far a look got that stopped at its time limit, or that git did not
/// answer ([`Unanswered`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CutShort {
    /// Not through the folders, or not to what the repository it may be in
    /// has checked out: the workspace may hold others, or be in a repository.
    Walking,
    /// Through the folders, but git had not answered for the repositories at
    /// `unread`.
    Reading { unread: HashSet<PathBuf> },
}

impl From<Checkout> for Looked {
    fn from(checkout: Checkout) -> Self {
        Self {
            checkout,
            cut_short: None,
        }
    }
}

impl Looked {
    /// What the workspace has checked out as far as is known, when it had
    /// `before` until now: what this found, and, where its search was cut
    /// short, what it did not reach as it was. That is each repository the
    /// workspace may still hold, after those found, or the one it is in.
    pub(super) fn or_before(self, before: &Checkout) -> Checkout {
        let Some(cut_short) = self.cut_short else {
            return self.checkout;
        };
        match before {
            Checkout::NotGit => self.checkout,
            Checkout::Repos {
                repos: before,
                left_out: left_out_before,
            } => {
                let (mut repos, left_out) =
                    if let Checkout::Repos { repos, left_out } = self.checkout {
                        (repos, left_out)
                    } else {
                        (Vec::new(), 0)
                    };
                for repo in before {
                    let may_be_there = match &cut_short {
                        CutShort::Walking => true,
                        CutShort::Reading { unread } => unread.contains(&repo.folder),
                    };
                    if may_be_there && repos.iter().all(|found| found.folder != repo.folder) {
                        repos.push(repo.clone());
                    }
                }
                // Those left out have no names, so one may be in both.
                let may_be_left_out = match &cut_short {
                    CutShort::Walking => *left_out_before,
                    CutShort::Reading { unread } => unread.len().min(*left_out_before),
                };
                let left_out = left_out
                    .max(may_be_left_out)
                    .max(repos.len().saturating_sub(MAX_REPOS));
                repos.truncate(MAX_REPOS);
                if repos.is_empty() {
                    return Checkout::NotGit;
                }
                Checkout::Repos { repos, left_out }
            }
            Checkout::Detached { .. }
            | Checkout::NoForge { .. }
            | Checkout::DefaultBranch { .. }
            | Checkout::Branch { .. } => {
                let may_be_in_it = match cut_short {
                    CutShort::Walking => self.checkout == Checkout::NotGit,
                    CutShort::Reading { .. } => false,
                };
                if may_be_in_it {
                    before.clone()
                } else {
                    self.checkout
                }
            }
        }
    }
}

/// One repository a workspace in no repository holds, whose checkout is
/// looked up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HeldRepo {
    /// Its folder, absolute and UTF-8, as `rho/git/repos` names it.
    pub(crate) folder: PathBuf,
    /// Never [`Checkout::Repos`]; [`Checkout::branch`] is always some.
    pub(crate) checkout: Checkout,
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
            Self::NotGit | Self::NoForge { .. } | Self::Repos { .. } => None,
        }
    }

    /// What the repository at `folder` the workspace holds has checked out;
    /// `None` when it holds none there that is looked up.
    pub(super) fn repo(&self, folder: &Path) -> Option<&Self> {
        match self {
            Self::Repos { repos, .. } => repos
                .iter()
                .find(|repo| repo.folder == folder)
                .map(|repo| &repo.checkout),
            Self::NotGit
            | Self::Detached { .. }
            | Self::NoForge { .. }
            | Self::DefaultBranch { .. }
            | Self::Branch { .. } => None,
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
            Self::NotGit | Self::NoForge { .. } | Self::Repos { .. } => &[],
        }
    }

    /// The host whose adapter it is looked up by commit on, if it is.
    pub(super) fn by_commit_on(&self) -> Option<&str> {
        let branch = self.branch()?;
        branch.head.oid().map(|_| branch.repo.host.as_str())
    }

    /// Drops its commit, once `host`'s adapter said it goes by branch, when
    /// it is looked up by commit there: a branch is looked up by name alone,
    /// and a detached head and the default branch not at all. So does each
    /// repository the workspace holds, and one with nothing left to look up
    /// goes.
    pub(super) fn go_by_branch(&mut self, host: &str) {
        if let Self::Repos { repos, .. } = self {
            for repo in &mut *repos {
                repo.checkout.go_by_branch(host);
            }
            repos.retain(|repo| repo.checkout.branch().is_some());
            return;
        }
        if self.by_commit_on() != Some(host) {
            return;
        }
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
            Self::NotGit | Self::NoForge { .. } | Self::Repos { .. } => {}
        }
    }
}

/// What `workspace`, which is `worktree`, has checked out: `git
/// symbolic-ref --short -q HEAD` names the branch (exit 1 means none, and
/// `rev-parse --short HEAD` names the commit), and `origin` its repository,
/// when `forges` trusts its host. On a host whose adapter goes by commit, a
/// branch is looked up with its commit, and so are a detached head and the
/// default branch, which have no pull request of their own, when HEAD has
/// commits `origin`'s default branch doesn't ([`by_commit`]). It asks `git`
/// alone, never an adapter, so one that hangs holds up no list of sessions.
///
/// # Errors
///
/// [`Unanswered`] when git did not finish in time, or failed though the
/// workspace may be in a repository: that says nothing of what it has
/// checked out.
pub(crate) async fn resolve(
    forges: &ForgeRegistry,
    workspace: &Path,
    worktree: Worktree,
) -> Result<Checkout, Unanswered> {
    let head = git(workspace, &["symbolic-ref", "--short", "-q", "HEAD"]).await?;
    match head.status.code() {
        Some(0) => {}
        Some(1) => {
            let commit = git(workspace, &["rev-parse", "--short", "HEAD"]).await?;
            if !commit.status.success() {
                return Err(Unanswered);
            }
            let commit = stdout(&commit);
            let lookup = match origin(forges, workspace).await? {
                Some(repo) => by_commit(forges, workspace, &repo, None, true).await?,
                None => None,
            };
            return Ok(Checkout::Detached { commit, lookup });
        }
        Some(_) | None => {
            let (tell, found) = oneshot::channel();
            let folder = workspace.to_path_buf();
            // Not a blocking task of the runtime, which its stop would wait
            // for. One that can't start drops `tell`, which is no answer.
            let _ = std::thread::Builder::new()
                .name("git-search".into())
                .spawn(move || tell.send(git_may_find_repository(&folder)));
            return match tokio::time::timeout(GIT_DEADLINE, found).await {
                Ok(Ok(false)) => Ok(Checkout::NotGit),
                Ok(Ok(true) | Err(_)) | Err(_) => Err(Unanswered),
            };
        }
    }
    let branch = stdout(&head);
    let repo = match origin(forges, workspace).await? {
        Some(repo) if forges.trusts(&repo.host).await => repo,
        Some(_) | None => return Ok(Checkout::NoForge { branch }),
    };
    if forges.adapter(&repo.host).await.is_some()
        && default_branch(workspace).await?.as_ref() == Some(&branch)
    {
        let lookup = by_commit(forges, workspace, &repo, Some(&branch), true).await?;
        return Ok(Checkout::DefaultBranch { branch, lookup });
    }
    let (branch, builds_on) =
        match by_commit(forges, workspace, &repo, Some(&branch), false).await? {
            Some(ByCommit { branch, builds_on }) => (branch, builds_on),
            None => {
                let head = Head::Branch(branch);
                (BranchId { repo, head }, Vec::new())
            }
        };
    Ok(Checkout::Branch {
        branch,
        worktree,
        builds_on,
    })
}

/// The default branch of `workspace`'s `origin`, as the clone or a later
/// `git remote set-head` kept it; `None` when neither did.
async fn default_branch(workspace: &Path) -> Result<Option<String>, Unanswered> {
    let args = ["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"];
    let output = git(workspace, &args).await?;
    let head = output.status.success().then(|| stdout(&output));
    Ok(head.and_then(|head| head.strip_prefix("origin/").map(str::to_owned)))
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
) -> Result<Option<ByCommit>, Unanswered> {
    let Some(adapter) = forges.adapter(&repo.host).await else {
        return Ok(None);
    };
    // With `no_pr` there is no lookup by name to keep, and without its commit
    // nothing would ask an edited adapter how it goes now.
    let before_edit = if no_pr {
        None
    } else {
        adapter.went_by_commit()
    };
    match adapter.goes_by_commit().or(before_edit) {
        Some(true) | None => {}
        Some(false) => return Ok(None),
    }
    let Some((oid, local)) = local_commits(workspace).await? else {
        return Ok(None);
    };
    if no_pr && local.is_empty() {
        return Ok(None);
    }
    let builds_on = local.into_iter().filter(|commit| *commit != oid).collect();
    let head = Head::Commit {
        oid,
        branch: branch.map(str::to_owned),
    };
    Ok(Some(ByCommit {
        branch: BranchId {
            repo: repo.clone(),
            head,
        },
        builds_on,
    }))
}

/// The commit HEAD is at, whole, and HEAD with the commits below it that
/// `origin`'s default branch doesn't have, nearest first and
/// [`BUILDS_ON_AT_MOST`] below HEAD at most: none when that branch has
/// HEAD. When the clone keeps no default branch, git can't tell, and every
/// commit counts.
async fn local_commits(workspace: &Path) -> Result<Option<(String, Vec<String>)>, Unanswered> {
    let head = git(workspace, &["rev-parse", "--verify", "-q", "HEAD"]).await?;
    if !head.status.success() {
        return Ok(None);
    }
    let oid = stdout(&head);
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
        .then(|| stdout(&listed).lines().map(str::to_owned).collect());
    Ok(local.map(|local| (oid, local)))
}

/// The files of a repository don't say all of what it is looked up by.
pub(crate) struct AskGit;

/// git did not say what a repository has checked out: it could not start,
/// ran past its deadline, or failed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unanswered;

/// What a repository that a workspace in none holds has checked out, when
/// that is looked up, as its `.git` files say: it is on `branch`, or on
/// none, with `origin` at `origin_url`, whose default branch is
/// `origin_head`. `None` on that default branch, which has no pull request
/// of its own, or with no `origin` on a host `forges` trusts. Only git says
/// what a host whose adapter goes by commit, or hasn't said yet, is asked.
pub(crate) async fn held_by_files(
    forges: &ForgeRegistry,
    branch: Option<&str>,
    origin_url: Option<&str>,
    origin_head: Option<&str>,
) -> Result<Option<Checkout>, AskGit> {
    let repo = match origin_url {
        Some(url) => repo_at(forges, url).await,
        None => None,
    };
    let Some(repo) = repo else {
        return Ok(None);
    };
    if !forges.trusts(&repo.host).await {
        return Ok(None);
    }
    if let Some(adapter) = forges.adapter(&repo.host).await {
        if adapter.goes_by_commit() != Some(false) {
            return Err(AskGit);
        }
    }
    let branch = branch.filter(|branch| origin_head != Some(*branch));
    Ok(branch.map(|branch| Checkout::Branch {
        branch: BranchId {
            repo,
            head: Head::Branch(branch.to_owned()),
        },
        worktree: Worktree::Shared,
        builds_on: Vec::new(),
    }))
}

/// [`held_by_files`] for the repository at `folder`, read by git
/// ([`resolve`]).
pub(crate) async fn held_by_git(
    forges: &ForgeRegistry,
    folder: &Path,
) -> Result<Option<Checkout>, Unanswered> {
    let checkout = resolve(forges, folder, Worktree::Shared).await?;
    // With no adapter `resolve` leaves it to the lookup to say which branch
    // is the default.
    let on_default = match &checkout {
        Checkout::Branch { branch, .. } => {
            let default = default_branch(folder).await?;
            default.is_some() && default.as_deref() == branch.head.branch()
        }
        Checkout::NotGit
        | Checkout::Detached { .. }
        | Checkout::NoForge { .. }
        | Checkout::DefaultBranch { .. }
        | Checkout::Repos { .. } => false,
    };
    Ok((checkout.branch().is_some() && !on_default).then_some(checkout))
}

/// The repository `workspace`'s `origin` remote names on any forge, read as
/// the forge `forges` has for its host names repositories; `None` when it
/// has none.
pub(super) async fn origin(
    forges: &ForgeRegistry,
    workspace: &Path,
) -> Result<Option<RepoId>, Unanswered> {
    let output = git(workspace, &["remote", "get-url", "origin"]).await?;
    if !output.status.success() {
        return Ok(None);
    }
    match std::str::from_utf8(&output.stdout) {
        Ok(url) => Ok(repo_at(forges, url).await),
        Err(_) => Ok(None),
    }
}

/// The repository `url` names on any forge, read as the forge `forges` has
/// for its host names repositories.
async fn repo_at(forges: &ForgeRegistry, url: &str) -> Option<RepoId> {
    let repo = RepoId::from_url(url)?;
    if forges.adapter(&repo.host).await.is_some() {
        return RepoId::from_url_nested(url);
    }
    Some(repo)
}

/// `git -C workspace args`, run with the daemon's own environment within
/// [`GIT_DEADLINE`] ([`output_within`]), whatever its exit code; one a
/// signal ended has none, and said nothing. Past the deadline a warning
/// names the command and the deadline.
async fn git(workspace: &Path, args: &[&str]) -> Result<Output, Unanswered> {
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
    match output_within(&mut command, workspace).await {
        Ok(output) if output.status.code().is_some() => Ok(output),
        Ok(_) | Err(_) => Err(Unanswered),
    }
}

/// `output`'s stdout, trimmed.
fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[cfg(test)]
#[path = "checkout_tests.rs"]
mod tests;
