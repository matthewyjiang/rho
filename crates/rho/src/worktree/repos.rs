//! A session worktree for a workspace in no repository that holds several
//! ([`add_repos`]): a git worktree of each repository, all on one new
//! branch, under one folder of the worktree directory that holds each at
//! its place in the workspace, so `<workspace>/src/<repo>` is
//! `<folder>/src/<repo>`. The session works in the folder.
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

use futures_util::{future::join_all, stream, StreamExt as _};
use rho_protocol::SessionWorktree;
use rho_sdk::CancellationToken;

use super::{
    canonical, check_out,
    cut_short::giving_up_at,
    folder::Linked,
    git_dir_of, new_name, opening, present, remove_tree,
    repository::{refuse_taken, resolved, toplevel},
    start_by, succeeded, tip_of, Allowed, Kind, Made, Opening, Programs, Start, Started,
    WorktreeError, FETCH_TIMEOUT,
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
    /// The folder that holds them, which the session works in, their one
    /// branch, and the workspace they were added from.
    pub(crate) worktree: SessionWorktree,
    /// Each of them, in the order asked.
    pub(crate) repos: Vec<AddedRepo>,
    /// Keeps the folder from being deleted until its job names it.
    pub(crate) opening: Opening,
}

/// One repository's worktree in an [`AddedRepos`] folder.
#[derive(Debug)]
pub(crate) struct AddedRepo {
    /// Where it is in the folder, as its repository is in the workspace.
    pub(crate) folder: PathBuf,
    pub(crate) started: Started,
    /// The commit its branch started at.
    pub(crate) start: String,
}

/// The worktree of the repository at `folder` in the folder of worktrees
/// `of`.
fn in_folder(of: &SessionWorktree, folder: &Path) -> SessionWorktree {
    SessionWorktree {
        branch: of.branch.clone(),
        path: of.path.join(folder),
        origin: of.origin.join(folder),
    }
}

/// Adds, under a new folder of `root`, a worktree of each of `repos`: the
/// folders, relative to `workspace`, a canonical directory, of repositories
/// it holds. Each is on one new branch, from where `start` says for its
/// repository, at the same place in the folder as its repository in
/// `workspace`. The folder and the branch share one name, the workspace's
/// directory name and a random suffix, as a worktree of one repository's
/// do.
///
/// Once one can't be added or the daemon is `stopping`, fetches end and no
/// checkout starts. Those that run finish, or end at the stop. Then the
/// folder goes with all in it, and so do git's records of the worktrees and
/// their branches: nothing is left, or the error says what is. Two checkouts
/// of one repository are refused before anything is made.
pub(crate) async fn add_repos(
    root: &Path,
    workspace: &Path,
    repos: &[PathBuf],
    start: Start,
    allowed: Allowed,
    stopping: &CancellationToken,
) -> Result<AddedRepos, WorktreeError> {
    let name = new_name(workspace);
    if let Some((one, other)) = same_repository(workspace, repos).await? {
        return Err(WorktreeError::SameRepository {
            workspace: workspace.to_owned(),
            one,
            other,
        });
    }
    let programs = allowed.below_project();
    // Before anything is made, so there is nothing to undo.
    let deadline = tokio::time::Instant::now() + FETCH_TIMEOUT;
    let give_up = &CancellationToken::new();
    let branch = &format!("rho/{name}");
    let starts = join_all(repos.iter().map(|folder| async move {
        let repository = workspace.join(folder);
        let at = start_at(repository, branch, start, deadline, programs, give_up).await;
        if at.is_err() {
            // The others end too, and are waited for: one ended amid a write
            // of git's leaves a lock in the repository.
            give_up.cancel();
        }
        at
    }));
    let mut starts = giving_up_at(stopping, give_up, starts).await;
    // One that failed by itself, if any, is why the others gave up.
    let failed = |start: &Result<_, WorktreeError>| start.as_ref().is_err_and(|e| !e.is_stop());
    if let Some(failed) = starts.iter().position(failed) {
        starts.swap_remove(failed)?;
    }
    let starts = starts.into_iter().collect::<Result<Vec<_>, _>>()?;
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
        branch: branch.clone(),
        path,
        origin: workspace.to_path_buf(),
    };
    let each: Vec<_> = repos
        .iter()
        .map(|repo| in_folder(&worktree, repo))
        .collect();
    let tried = until_one_fails(each.len(), stopping, |ix| {
        let added = check_out(&each[ix], &starts[ix].1, programs, Some(stopping));
        async move { added.await.map(drop) }
    })
    .await;
    let each_tried = tried.iter().map(|(ix, _)| *ix).collect::<Vec<_>>();
    let error = match tried.into_iter().find_map(|(_, added)| added.err()) {
        Some(error) => error,
        None if each_tried.len() < repos.len() => WorktreeError::Stopping,
        None => {
            let made = Made {
                worktree: worktree.clone(),
                kind: Kind::Folder(repos.to_vec()),
                starts: starts.iter().map(|(_, commit)| commit.clone()).collect(),
            };
            made.remember();
            let repos = repos.iter().zip(starts);
            return Ok(AddedRepos {
                repos: repos
                    .map(|(folder, (started, start))| AddedRepo {
                        folder: folder.clone(),
                        started,
                        start,
                    })
                    .collect(),
                worktree,
                opening,
            });
        }
    };
    let left = discard_new(
        &root,
        &worktree.path,
        each_tried
            .into_iter()
            .map(|ix| (&each[ix], Some(starts[ix].1.as_str()))),
    )
    .await;
    Err(and_left(error, &left))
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
/// names wrongly, and have no `branch` yet.
async fn start_at(
    repository: PathBuf,
    branch: &str,
    start: Start,
    deadline: tokio::time::Instant,
    programs: Programs,
    stopping: &CancellationToken,
) -> Result<(Started, String), WorktreeError> {
    let toplevel = toplevel(&repository).await?;
    if toplevel != repository {
        return Err(WorktreeError::Git {
            action: "rev-parse".to_owned(),
            repository,
            detail: format!("git has its repository at {}", toplevel.display()),
        });
    }
    refuse_taken(&repository, branch).await?;
    let (started, commit) = start_by(&repository, start, deadline, programs, stopping).await?;
    let commit = resolved(&repository, &commit).await?;
    Ok((started, commit))
}

/// Removes the folder of worktrees `worktree` that [`add_repos`] just made of
/// `repos`, with all in it, and their branches, as when adding one fails,
/// each from its commit in `starts`, if there is one. The error says what is
/// left.
pub(super) async fn discard_repos(
    worktree: &SessionWorktree,
    repos: &[PathBuf],
    starts: &[String],
) -> Result<(), WorktreeError> {
    let folder = &worktree.path;
    let each: Vec<_> = repos.iter().map(|repo| in_folder(worktree, repo)).collect();
    let starts = starts.iter().map(|start| Some(start.as_str()));
    let new = each.iter().zip(starts.chain(std::iter::repeat(None)));
    let left = discard_new(folder.parent().unwrap_or(folder), folder, new).await;
    match left.is_empty() {
        true => Ok(()),
        false => Err(WorktreeError::Left(left.join("; "))),
    }
}

/// Undoes the adding of the worktrees `tried`, each with the commit it
/// started at if that is known ([`forget_new`]), in `folder`, the new one in
/// `root` that holds nothing else: everything in it, also what a hook left
/// there, then git's record of each, then its branch, which git keeps when a
/// checkout fails. Returns what is left and why. Nothing else in a repository
/// is touched.
//
// Never `git worktree prune`: it forgets every worktree whose folder is
// missing now, as on a disk not mounted. And only the folder is deleted, not
// each worktree by its path, which a hook can have made lead elsewhere:
// `remove_tree` follows no link, in the folder or in its place.
pub(super) async fn discard_new<'a>(
    root: &Path,
    folder: &Path,
    tried: impl Iterator<Item = (&'a SessionWorktree, Option<&'a str>)>,
) -> Vec<String> {
    let mut left = Vec::new();
    let at = folder.to_owned();
    let removed = tokio::task::spawn_blocking(move || remove_tree(&at, &|| false)).await;
    let removed = removed.unwrap_or_else(|error| Err(std::io::Error::other(error)));
    if let (Err(error), Ok(true) | Err(_)) = (removed, present(folder)) {
        left.push(format!("{}: {error}", folder.display()));
    }
    for (repo, start) in tried {
        if let Err(error) = forget_new(root, repo, start).await {
            left.push(error.to_string());
        }
    }
    left
}

/// Has git forget `repo`, a new worktree below `root`, unless files of it are
/// left, and deletes its branch, unless that is no longer at `start`, when
/// given: then a hook committed there.
async fn forget_new(
    root: &Path,
    repo: &SessionWorktree,
    start: Option<&str>,
) -> Result<(), WorktreeError> {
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
    if let Some(tip) = unmoved_tip(repo, start).await? {
        // Git compares as it deletes.
        let action = format!("delete branch {branch}");
        let branch = format!("refs/heads/{branch}");
        succeeded(repository, &action, ["update-ref", "-d", &branch, &tip]).await?;
    }
    Ok(())
}

/// The commit the new branch of `repo` is at, if git made it. Refuses one no
/// longer at `start`, when given: then a hook committed there.
pub(super) async fn unmoved_tip(
    repo: &SessionWorktree,
    start: Option<&str>,
) -> Result<Option<String>, WorktreeError> {
    let tip = tip_of(&repo.origin, &repo.branch).await?;
    match (&tip, start) {
        (Some(tip), Some(start)) if tip != start => Err(WorktreeError::Git {
            action: format!("delete branch {}", repo.branch),
            repository: repo.origin.clone(),
            detail: format!("it moved from where it started, to {tip}"),
        }),
        _ => Ok(tip),
    }
}

/// The first two of `repos`, folders relative to `workspace` of
/// repositories it holds, that are checkouts of one repository, as a clone
/// and a worktree of it are, by the Git directory they share; `None` when
/// each is of its own. A worktree of each would make the same branch in it.
async fn same_repository(
    workspace: &Path,
    repos: &[PathBuf],
) -> Result<Option<(PathBuf, PathBuf)>, WorktreeError> {
    let each: Vec<PathBuf> = repos.iter().map(|folder| workspace.join(folder)).collect();
    let dirs: Vec<_> = stream::iter(each)
        .map(|repository| async move { git_dir_of(&repository).await })
        .buffered(CHECKOUTS_AT_ONCE)
        .collect()
        .await;
    let mut seen: HashMap<PathBuf, &PathBuf> = HashMap::new();
    for (folder, dir) in repos.iter().zip(dirs) {
        if let Some(first) = seen.insert(dir?, folder) {
            return Ok(Some((first.clone(), folder.clone())));
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "repos_tests.rs"]
mod tests;
