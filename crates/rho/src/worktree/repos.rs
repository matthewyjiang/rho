//! A session worktree of several repositories ([`add_repos`]): a git worktree
//! of each, wherever it lies, all on one new branch, under one folder of the
//! worktree directory that holds each at the place its caller chose.
//!
//! The folder holds nothing of rho's but the worktrees. Every repository
//! fetches its `origin` at once, under one [`FETCH_TIMEOUT`] for all, then
//! at most [`CHECKOUTS_AT_ONCE`] check out at a time. Two checkouts of one
//! repository can't both have one ([`same_repository`]): each would make the
//! one branch in it.

use std::{
    collections::HashMap,
    future::{ready, Future},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use futures_util::{future::try_join_all, stream, StreamExt as _};
use rho_protocol::SessionWorktree;
use rho_sdk::CancellationToken;

use super::{
    canonical, check_out, folder::Linked, git_dir_of, made::own_of, new_name, opening, place_in,
    present, remove_tree, repository::toplevel, start_by, succeeded, tip_of, Allowed, Kind, Made,
    Opening, Placed, Programs, Start, Started, WorktreeError, FETCH_TIMEOUT,
};

/// The most repositories that check out at once.
//
// As the daemon's other git work in a folder of repositories
// (`machine_git::REPOS_AT_ONCE`): a folder of 30 repositories writes 8
// checkouts at a time, not 30 together. Fetches wait on the network, not
// the disk, so they all run at once under one limit instead.
const CHECKOUTS_AT_ONCE: usize = 8;

/// A worktree of each of several repositories, added for a session.
#[derive(Debug)]
pub(crate) struct AddedRepos {
    /// The folder that holds them, their one branch, and the workspace they
    /// were added for.
    pub(crate) worktree: SessionWorktree,
    /// Where the session works: at the workspace's place in the worktree of
    /// the repository it is in, else the folder.
    pub(crate) cwd: PathBuf,
    /// What each started from, in the order asked.
    pub(crate) started: Vec<Started>,
    /// Keeps the folder from being deleted until its job names it.
    pub(crate) opening: Opening,
}

/// The worktree of `repo` in the folder of worktrees `of`.
fn in_folder(of: &SessionWorktree, repo: &Placed) -> SessionWorktree {
    SessionWorktree {
        branch: of.branch.clone(),
        path: of.path.join(&repo.place),
        origin: repo.repository.clone(),
    }
}

/// Adds, under a new folder of `root`, a worktree of each of `repos`, whose
/// places in it are apart, for a session asked to work in `workspace`, a
/// canonical directory. Each is on one new branch, from where `start` says
/// for its repository. The folder and the branch share one name, that of the
/// repository of `repos` the workspace is in, else the workspace's, and a
/// random suffix, as a worktree of one repository's do.
///
/// Once one can't be added or the daemon is `stopping`, fetches end and no
/// checkout starts; those that run finish. Then the folder goes with all in
/// it, and so do git's records of the worktrees and their branches: nothing
/// is left, or the error says what is. Two checkouts of one repository are
/// refused before anything is made.
pub(crate) async fn add_repos(
    root: &Path,
    workspace: &Path,
    repos: &[Placed],
    start: Start,
    allowed: Allowed,
    stopping: &CancellationToken,
) -> Result<AddedRepos, WorktreeError> {
    let name = new_name(own_of(workspace, repos).map_or(workspace, |own| &own.repository));
    if let Some((one, other)) = same_repository(repos).await? {
        return Err(WorktreeError::SameRepository { one, other });
    }
    let programs = allowed.below_project();
    // Before anything is made, so there is nothing to undo.
    let deadline = tokio::time::Instant::now() + FETCH_TIMEOUT;
    let fetches = repos
        .iter()
        .map(|repo| start_at(repo.repository.clone(), start, deadline, programs));
    let starts = tokio::select! {
        biased;
        () = stopping.cancelled() => return Err(WorktreeError::Stopping),
        starts = try_join_all(fetches) => starts?,
    };
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |error| WorktreeError::Io { path, error }
    };
    std::fs::create_dir_all(root).map_err(io(root))?;
    let root = canonical(root)?;
    let path = root.join(&name);
    std::fs::create_dir(&path).map_err(io(&path))?;
    let opening = opening(&path);
    let worktree = SessionWorktree {
        branch: format!("rho/{name}"),
        path,
        origin: workspace.to_path_buf(),
    };
    let each: Vec<_> = repos
        .iter()
        .map(|repo| in_folder(&worktree, repo))
        .collect();
    let tried = until_one_fails(each.len(), stopping, |ix| {
        let SessionWorktree {
            branch,
            path,
            origin,
        } = &each[ix];
        let added = check_out(origin, branch, path, &starts[ix].1, programs);
        async move { added.await.map(drop) }
    })
    .await;
    let each_tried = tried.iter().map(|(ix, _)| *ix).collect::<Vec<_>>();
    let placed = match tried.into_iter().find_map(|(_, added)| added.err()) {
        Some(error) => Err(error),
        None if each_tried.len() < repos.len() => Err(WorktreeError::Stopping),
        None => cwd_in(&worktree, repos),
    };
    let error = match placed {
        Err(error) => error,
        Ok(cwd) => {
            let made = Made {
                worktree: worktree.clone(),
                kind: Kind::Folder(repos.to_vec()),
            };
            made.remember();
            return Ok(AddedRepos {
                started: starts.into_iter().map(|(started, _)| started).collect(),
                worktree,
                cwd,
                opening,
            });
        }
    };
    let left = discard_new(
        &root,
        &worktree.path,
        each_tried.into_iter().map(|ix| &each[ix]),
    )
    .await;
    Err(and_left(error, &left))
}

/// Where a session asked to work in the origin of `worktree`, a new folder of
/// worktrees of `repos`, works in it.
fn cwd_in(worktree: &SessionWorktree, repos: &[Placed]) -> Result<PathBuf, WorktreeError> {
    let Some(own) = own_of(&worktree.origin, repos) else {
        return Ok(worktree.path.clone());
    };
    let at = SessionWorktree {
        path: worktree.path.join(&own.place),
        ..worktree.clone()
    };
    Ok(place_in(&at, &own.repository)?.1)
}

/// `error`, of adding what is gone again but for what `left` names.
pub(super) fn and_left(error: WorktreeError, left: &[String]) -> WorktreeError {
    if left.is_empty() {
        return error;
    }
    WorktreeError::Kept {
        left: left.join("; "),
        error: Box::new(error),
    }
}

/// Runs `run` for each number below `count`, at most [`CHECKOUTS_AT_ONCE`]
/// at a time, and starts none once one failed or the daemon is `stopping`:
/// how each that started ended.
async fn until_one_fails<E, F: Future<Output = Result<(), E>>>(
    count: usize,
    stopping: &CancellationToken,
    run: impl Fn(usize) -> F,
) -> Vec<(usize, Result<(), E>)> {
    let failed = &AtomicBool::new(false);
    stream::iter(0..count)
        .take_while(|_| ready(!failed.load(Ordering::Relaxed) && !stopping.is_cancelled()))
        .map(|ix| {
            let run = run(ix);
            async move {
                let ended = run.await;
                failed.fetch_or(ended.is_err(), Ordering::Relaxed);
                (ix, ended)
            }
        })
        .buffer_unordered(CHECKOUTS_AT_ONCE)
        .collect()
        .await
}

/// Where the worktree of the repository at `repository` starts, as
/// `start` says, fetching until `deadline`, and the commit to add it at.
/// The repository must be its own top, not a folder in one a `.git` file
/// names wrongly.
async fn start_at(
    repository: PathBuf,
    start: Start,
    deadline: tokio::time::Instant,
    programs: Programs,
) -> Result<(Started, String), WorktreeError> {
    let toplevel = toplevel(&repository).await?;
    if toplevel != repository {
        return Err(WorktreeError::Git {
            action: "rev-parse".to_owned(),
            repository,
            detail: format!("git has its repository at {}", toplevel.display()),
        });
    }
    Ok(start_by(&repository, start, deadline, programs).await)
}

/// Removes the folder of worktrees `worktree` that [`add_repos`] just made of
/// `repos`, with all in it, and their branches, as when adding one fails. The
/// error says what is left.
pub(super) async fn discard_repos(
    worktree: &SessionWorktree,
    repos: &[Placed],
) -> Result<(), WorktreeError> {
    let folder = &worktree.path;
    let each: Vec<_> = repos.iter().map(|repo| in_folder(worktree, repo)).collect();
    let left = discard_new(folder.parent().unwrap_or(folder), folder, each.iter()).await;
    match left.is_empty() {
        true => Ok(()),
        false => Err(WorktreeError::Left(left.join("; "))),
    }
}

/// Undoes the adding of the worktrees `tried` in `folder`, the new one
/// in `root` that holds nothing else: everything in it, also what a hook left
/// there, then git's record of each, then its branch, which git keeps when a
/// checkout fails. Returns what is left and why. Nothing else in a repository
/// is touched.
//
// Never `git worktree prune`: it forgets every worktree whose folder is
// missing now, as on a disk not mounted. And only the folder is deleted, not
// each worktree by its path, which a hook can have made lead elsewhere:
// `remove_tree` follows no link, in the folder or in its place.
pub(super) async fn discard_new(
    root: &Path,
    folder: &Path,
    tried: impl Iterator<Item = &SessionWorktree>,
) -> Vec<String> {
    let mut left = Vec::new();
    let at = folder.to_owned();
    let removed = tokio::task::spawn_blocking(move || remove_tree(&at, &|| false)).await;
    let removed = removed.unwrap_or_else(|error| Err(std::io::Error::other(error)));
    if let (Err(error), Ok(true) | Err(_)) = (removed, present(folder)) {
        left.push(format!("{}: {error}", folder.display()));
    }
    for repo in tried {
        if let Err(error) = forget_new(root, repo).await {
            left.push(error.to_string());
        }
    }
    left
}

/// Has git forget `repo`, a new worktree below `root`, unless files of it are
/// left, and deletes its branch.
async fn forget_new(root: &Path, repo: &SessionWorktree) -> Result<(), WorktreeError> {
    let (repository, branch) = (&repo.origin, repo.branch.as_str());
    // Git would delete what is there.
    if present(&repo.path)? {
        return Err(WorktreeError::Git {
            action: "worktree remove".to_owned(),
            repository: repository.clone(),
            detail: format!("{} on branch {branch} is still there", repo.path.display()),
        });
    }
    let place = repo.path.strip_prefix(root).unwrap_or(&repo.path);
    if let Some(linked) = Linked::kept_for(&git_dir_of(repository).await?, root, place)? {
        // Git leaves it locked when it is killed.
        linked.forget_locked(&repo.path).await?;
    }
    if tip_of(repository, branch).await?.is_some() {
        succeeded(repository, "branch -D", ["branch", "-D", branch]).await?;
    }
    Ok(())
}

/// The first two of `repos` that are checkouts of one repository, as a clone
/// and a worktree of it are, by the Git directory they share; `None` when
/// each is of its own. A worktree of each would make the same branch in it.
async fn same_repository(repos: &[Placed]) -> Result<Option<(PathBuf, PathBuf)>, WorktreeError> {
    // Collected, since a stream that borrows `repos` is not `Send` enough.
    let each: Vec<PathBuf> = repos.iter().map(|repo| repo.repository.clone()).collect();
    let dirs: Vec<_> = stream::iter(each)
        .map(|repository| async move { git_dir_of(&repository).await })
        .buffered(CHECKOUTS_AT_ONCE)
        .collect()
        .await;
    let mut seen: HashMap<PathBuf, &PathBuf> = HashMap::new();
    for (Placed { repository, .. }, dir) in repos.iter().zip(dirs) {
        if let Some(first) = seen.insert(dir?, repository) {
            return Ok(Some((first.clone(), repository.clone())));
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "repos_tests.rs"]
mod tests;
