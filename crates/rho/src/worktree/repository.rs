//! A session's workspace may be inside another linked checkout. Keep its
//! merge base while it exists, but don't depend on it for restoration.

use std::path::{Path, PathBuf};

use rho_protocol::SessionWorktree;

use super::{answered, canonical, git, succeeded, unowned, Linked, Ran, WorktreeError};

pub(crate) fn present(path: &Path) -> Result<bool, WorktreeError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(WorktreeError::Io {
            path: path.to_owned(),
            error,
        }),
    }
}

fn invalid(path: &Path, detail: &str) -> WorktreeError {
    WorktreeError::Git {
        action: "rev-parse".to_owned(),
        repository: path.to_owned(),
        detail: detail.to_owned(),
    }
}

/// The top of the checkout `path` is in, canonical.
pub(super) async fn toplevel(path: &Path) -> Result<PathBuf, WorktreeError> {
    // In English, which the refusal below reads.
    let args = ["rev-parse", "--show-toplevel"];
    match git(path, args, &[("LC_ALL", "C")]).await? {
        Ran::Succeeded(stdout) => canonical(Path::new(&stdout)),
        Ran::Failed { stderr, .. } if stderr.contains("not a git repository") => {
            Err(WorktreeError::NotARepository(path.to_path_buf()))
        }
        Ran::Failed { stderr, .. } => Err(invalid(path, &stderr)),
    }
}

/// Whether `path` is in a git repository, also when rho can't tell.
pub(crate) async fn in_repository(path: &Path) -> bool {
    !matches!(toplevel(path).await, Err(WorktreeError::NotARepository(_)))
}

/// Whether a folder in `folder`, or in one of those, is a repository's
/// checkout: a folder of worktrees was added from such a folder.
pub(crate) fn holds_repositories(folder: &Path) -> bool {
    let folders = |at: &Path| {
        let entries = std::fs::read_dir(at).into_iter().flatten().flatten();
        entries.map(|entry| entry.path()).filter(|at| at.is_dir())
    };
    // Not a submodule, whose `.git` is a file.
    let checkout = |at: PathBuf| at.join(".git").is_dir();
    folders(folder).any(|at| folders(&at).any(checkout) || checkout(at))
}

/// Where `path`, canonical, is in the checkout it is in: also where a
/// session asked to work there does in a worktree of its own.
pub(crate) async fn place_in_repository(path: &Path) -> Result<PathBuf, WorktreeError> {
    let toplevel = toplevel(path).await?;
    let place = path.strip_prefix(&toplevel);
    place
        .map(Path::to_owned)
        .map_err(|_| invalid(path, "git gives a checkout that does not hold it"))
}

/// Whether `folder`, canonical, is all of one repository's main checkout, which
/// needs nothing outside it: a worktree of it has what is in `folder` and no
/// more. Git says so, as a `.git` there can be no repository, or lead to
/// another one. A submodule and a linked worktree are none.
pub(crate) async fn is_whole_project(folder: &Path) -> bool {
    let Ok(found) = checkout(folder).await else {
        return false;
    };
    found.root == folder
        && [&found.admin, &found.common]
            .into_iter()
            .all(|git_dir| git_dir.starts_with(folder))
}

pub(super) struct Repository {
    pub(super) root: PathBuf,
    pub(super) admin: PathBuf,
    pub(super) common: PathBuf,
}

pub(super) async fn checkout(path: &Path) -> Result<Repository, WorktreeError> {
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--absolute-git-dir",
        "--git-common-dir",
    ];
    let paths = succeeded(path, "rev-parse", args).await?;
    let mut lines = paths.lines();
    let (Some(root), Some(admin), Some(common), None) =
        (lines.next(), lines.next(), lines.next(), lines.next())
    else {
        return Err(invalid(
            path,
            "git did not identify the checkout and repository",
        ));
    };
    Ok(Repository {
        root: canonical(Path::new(root))?,
        admin: canonical(Path::new(admin))?,
        common: canonical(Path::new(common))?,
    })
}

/// The checkout whose `HEAD` says whether a session's `worktree`, which git
/// has as `linked`, is merged: its origin, or, once that is gone, the
/// repository's main checkout.
pub(crate) async fn merge_origin(
    worktree: &SessionWorktree,
    linked: &Linked,
) -> Result<PathBuf, WorktreeError> {
    let missing = !present(&worktree.origin)?;
    let origin = match missing {
        true => {
            let listed = unowned::read(worktree.path.clone()).await?;
            canonical(&listed.worktree.origin)?
        }
        false => worktree.origin.clone(),
    };
    let base = checkout(&origin).await?;
    if base.root.starts_with(&worktree.path)
        || base.admin == linked.admin
        || base.common != linked.common
    {
        return Err(invalid(
            &origin,
            "not an independent checkout of the session's repository",
        ));
    }
    if missing && (base.root != origin || base.admin != linked.common) {
        return Err(invalid(&origin, "not the repository's main checkout"));
    }
    Ok(origin)
}

/// Git can add and remove worktrees directly from the shared Git directory,
/// even if both the child and its creating checkout are gone.
pub(crate) async fn for_restore(
    worktree: &SessionWorktree,
    common: Option<&Path>,
) -> Result<SessionWorktree, WorktreeError> {
    let mut resolved = worktree.clone();
    let Some(common) = common else {
        return Ok(resolved);
    };
    if present(&worktree.origin)? {
        let base = checkout(&worktree.origin).await?;
        if base.common != common || base.root.starts_with(&worktree.path) {
            return Err(invalid(
                &worktree.origin,
                "not an independent checkout of the recorded repository",
            ));
        }
    } else {
        let admin = succeeded(common, "rev-parse", ["rev-parse", "--absolute-git-dir"]).await?;
        if canonical(Path::new(&admin))? != common {
            return Err(invalid(common, "not the recorded Git directory"));
        }
        resolved.origin = common.to_owned();
    }
    Ok(resolved)
}

/// The canonical Git directory every worktree of the repository at `path`
/// shares, a bare one's too.
pub(crate) async fn git_dir_of(path: &Path) -> Result<PathBuf, WorktreeError> {
    // Relative to where it runs. `--path-format` needs git 2.31.
    let args = ["rev-parse", "--git-common-dir"];
    canonical(&path.join(succeeded(path, "rev-parse", args).await?))
}

/// The `.git` file that `admin`, git's record of a worktree, says is its.
pub(super) fn dot_git_named_by(admin: &Path) -> Option<PathBuf> {
    let named = crate::git::read_small(&admin.join("gitdir"))?;
    Some(admin.join(named.trim_end_matches(['\r', '\n'])))
}

/// Whether the repository at `origin` lists a worktree at `path`, on disk
/// or not.
pub(crate) async fn lists(origin: &Path, path: &Path) -> Result<bool, WorktreeError> {
    let args = ["worktree", "list", "--porcelain"];
    let listed = succeeded(origin, "worktree list", args).await?;
    Ok(listed
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .any(|listed| Path::new(listed) == path))
}

/// The commit `branch` is at in the repository at `origin`, if it has one.
pub(crate) async fn tip_of(origin: &Path, branch: &str) -> Result<Option<String>, WorktreeError> {
    let tip = format!("refs/heads/{branch}^{{commit}}");
    let verify = ["rev-parse", "--verify", "--quiet", tip.as_str()];
    answered(origin, "rev-parse", verify).await
}

/// Refuses a new branch that is there already, which nothing may undo.
pub(super) async fn refuse_taken(repository: &Path, branch: &str) -> Result<(), WorktreeError> {
    match tip_of(repository, branch).await? {
        None => Ok(()),
        Some(_) => Err(WorktreeError::Git {
            action: "worktree add".to_owned(),
            repository: repository.to_owned(),
            detail: format!("a branch named {branch} already exists"),
        }),
    }
}

/// The commit `named` is in `repository` now, so that it stays the same one
/// when `HEAD` moves. One there is none of stays as named, for git to refuse.
pub(super) async fn resolved(repository: &Path, named: &str) -> Result<String, WorktreeError> {
    let object = format!("{named}^{{commit}}");
    let verify = ["rev-parse", "--verify", "--quiet", object.as_str()];
    let commit = answered(repository, "rev-parse", verify).await?;
    Ok(commit.unwrap_or_else(|| named.to_owned()))
}
