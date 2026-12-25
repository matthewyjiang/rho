//! Where a new worktree starts: at the repository's `HEAD`, or at the tip of
//! the [`REMOTE`]'s default branch, fetched first. And that tip as last
//! fetched, without asking the remote.

use std::{ffi::OsStr, path::Path};

use rho_sdk::CancellationToken;

use super::{
    answered,
    cut_short::{giving_up_at, until_stopped},
    programs::{as_the_persons, command, Programs},
    ran, said,
    settings::Without,
    succeeded, Start, Started, WorktreeError, FETCH_TIMEOUT, REMOTE,
};
use crate::process_tree::LeftRunning;

/// Where a new worktree of the repository at `toplevel` starts, as `start`
/// says, and the commit, or `HEAD`, to add it at. A fetch runs with whose
/// `programs` git may start.
///
/// It gives up the fetch at `deadline`, as several fetches share one
/// [`FETCH_TIMEOUT`]. Once `stopping` it fails as
/// [`WorktreeError::Stopping`].
pub(super) async fn start_by(
    toplevel: &Path,
    start: Start,
    deadline: tokio::time::Instant,
    programs: Programs,
    stopping: &CancellationToken,
) -> Result<(Started, String), WorktreeError> {
    let head = || "HEAD".to_owned();
    Ok(match start {
        Start::Head => (Started::Head, head()),
        Start::Remote => {
            let give_up = CancellationToken::new();
            let fetch = giving_up_at(stopping, &give_up, fetch_tip(toplevel, programs, &give_up));
            let mut fetch = std::pin::pin!(fetch);
            let fetched = tokio::select! {
                biased;
                fetched = &mut fetch => Some(fetched),
                () = tokio::time::sleep_until(deadline) => None,
            };
            match fetched {
                Some(Ok(Some(tip))) => (Started::Remote(tip.label), tip.commit),
                Some(Ok(None)) => (Started::Head, head()),
                Some(Err(WorktreeError::Stopping)) => return Err(WorktreeError::Stopping),
                Some(Err(error)) => (Started::FellBack(error.to_string()), head()),
                None => {
                    // The git commands still asking the remote end first, so
                    // none holds a lock in the repository.
                    give_up.cancel();
                    let _ = fetch.await;
                    let secs = FETCH_TIMEOUT.as_secs();
                    let reason = format!("{REMOTE} did not answer within {secs} seconds");
                    (Started::FellBack(reason), head())
                }
            }
        }
    })
}

/// The commit the [`REMOTE`]'s default branch is at, as far as a repository
/// has it.
pub(super) struct RemoteTip {
    /// The branch, as `origin/main`.
    pub(super) label: String,
    pub(super) commit: String,
}

/// Fetches the [`REMOTE`]'s default branch into `repository`, recording it
/// as `origin/HEAD`, and returns its tip; `None` when the repository has no
/// such remote. The remote names its default each time, since git never
/// moves a recorded `origin/HEAD` when the remote's moves. When the fetch
/// fails but the repository has the whole commit the remote named, that
/// commit is used: a fetch that loses a ref's lock to another process, or
/// runs while a worktree is being added, fails after its objects arrive. Any
/// other failure is an error, never a stale commit. Once told to `give_up`,
/// it ends as [`WorktreeError::Stopping`].
async fn fetch_tip(
    repository: &Path,
    programs: Programs,
    give_up: &CancellationToken,
) -> Result<Option<RemoteTip>, WorktreeError> {
    let remotes = succeeded(repository, "remote", ["remote"]).await?;
    if !remotes.lines().any(|remote| remote == REMOTE) {
        return Ok(None);
    }
    if programs == Programs::Persons {
        let without = Without::read(repository, &[]).await?;
        if let Some(runs) = without.fetch_runs() {
            return Err(WorktreeError::FetchNeedsPrograms(runs));
        }
    }
    let listed = succeeded_until(
        repository,
        "ls-remote",
        ["ls-remote", "--symref", REMOTE, "HEAD"],
        programs,
        give_up,
    )
    .await?;
    // `ref: refs/heads/main<TAB>HEAD`, absent when the remote's HEAD is
    // detached.
    let mut heads = listed
        .lines()
        .filter_map(|line| line.strip_suffix("\tHEAD"));
    let branch = heads
        .clone()
        .find_map(|head| head.strip_prefix("ref: refs/heads/"))
        .ok_or_else(|| no_default(repository))?;
    // Absent when the branch has no commit yet.
    let commit = heads
        .find(|head| !head.starts_with("ref: "))
        .ok_or_else(|| no_default(repository))?;
    let target = format!("refs/remotes/{REMOTE}/{branch}");
    let commit = match fetch_branch(repository, branch, programs, give_up).await {
        // The remote may have moved since it named its commit.
        Ok(()) => tracked_tip(repository, branch)
            .await?
            .ok_or_else(|| no_default(repository))?,
        Err(WorktreeError::Stopping) => return Err(WorktreeError::Stopping),
        Err(error) if has_all_of(repository, commit, give_up).await? => {
            // A lock a crashed git left would keep the ref, which cleanup
            // reads, from ever moving again.
            tracing::warn!(%error, %commit, "a fetch brought the commit but could not move its ref");
            commit.to_owned()
        }
        Err(error) => return Err(error),
    };
    let head = format!("refs/remotes/{REMOTE}/HEAD");
    let record = ["symbolic-ref", head.as_str(), target.as_str()];
    // This worktree starts right without it, and another fetch that holds
    // its lock records the same.
    match succeeded_until(
        repository,
        "symbolic-ref",
        record,
        Programs::Persons,
        give_up,
    )
    .await
    {
        Ok(_) => {}
        Err(WorktreeError::Stopping) => return Err(WorktreeError::Stopping),
        Err(error) => tracing::warn!(%error, "could not record the remote's default branch"),
    }
    Ok(Some(RemoteTip {
        label: format!("{REMOTE}/{branch}"),
        commit,
    }))
}

/// Whether `repository` has `commit` with all it holds, as git checks what a
/// fetch brought: also when no ref names it yet. Unlike git's own check it
/// leaves out what each worktree has checked out (`--all`), since one being
/// added has no valid `HEAD` for a moment, which fails that check.
async fn has_all_of(
    repository: &Path,
    commit: &str,
    give_up: &CancellationToken,
) -> Result<bool, WorktreeError> {
    let walk = [
        "rev-list",
        "--quiet",
        "--objects",
        // What a partial clone left on the remote is not missing, and is not
        // fetched one object at a time to find out.
        "--exclude-promisor-objects",
        commit,
        "--not",
        "--branches",
        "--tags",
        "--remotes",
    ];
    match succeeded_until(repository, "rev-list", walk, Programs::Persons, give_up).await {
        Ok(_) => Ok(true),
        Err(WorktreeError::Git { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Fetches the [`REMOTE`]'s `branch` into its remote-tracking ref, leaving
/// `FETCH_HEAD` and submodules alone.
async fn fetch_branch(
    repository: &Path,
    branch: &str,
    programs: Programs,
    give_up: &CancellationToken,
) -> Result<(), WorktreeError> {
    let refspec = format!("+refs/heads/{branch}:refs/remotes/{REMOTE}/{branch}");
    let fetch = [
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
        REMOTE,
        refspec.as_str(),
    ];
    succeeded_until(repository, "fetch", fetch, programs, give_up)
        .await
        .map(drop)
}

fn no_default(repository: &Path) -> WorktreeError {
    WorktreeError::Git {
        action: "ls-remote".to_owned(),
        repository: repository.to_path_buf(),
        detail: format!("{REMOTE} names no default branch"),
    }
}

/// The [`REMOTE`]'s default branch, as `main`, that `repository` last
/// recorded, without asking the remote.
async fn remote_default(repository: &Path) -> Result<Option<String>, WorktreeError> {
    let reference = format!("refs/remotes/{REMOTE}/HEAD");
    let read = ["symbolic-ref", "--quiet", reference.as_str()];
    let prefix = format!("refs/remotes/{REMOTE}/");
    Ok(answered(repository, "symbolic-ref", read)
        .await?
        .and_then(|target| target.strip_prefix(&prefix).map(str::to_owned)))
}

/// The [`REMOTE`]'s default branch's tip as `repository` last fetched it,
/// without asking the remote; `None` when it records no default branch, or
/// never fetched the one it records.
pub(super) async fn remote_tip(repository: &Path) -> Result<Option<RemoteTip>, WorktreeError> {
    let Some(branch) = remote_default(repository).await? else {
        return Ok(None);
    };
    Ok(tracked_tip(repository, &branch)
        .await?
        .map(|commit| RemoteTip {
            label: format!("{REMOTE}/{branch}"),
            commit,
        }))
}

/// The commit the [`REMOTE`]'s `branch` was at when `repository` last
/// fetched it, if it did.
async fn tracked_tip(repository: &Path, branch: &str) -> Result<Option<String>, WorktreeError> {
    let object = format!("refs/remotes/{REMOTE}/{branch}^{{commit}}");
    let verify = ["rev-parse", "--verify", "--quiet", object.as_str()];
    answered(repository, "rev-parse", verify).await
}

/// [`succeeded`], unless told to `give_up` first: that ends git with all it
/// started. It runs in a process tree of its own, which on Unix has no
/// terminal, so ssh cannot stop it asking for a passphrase or a host key, and
/// of which nothing outlives it.
async fn succeeded_until(
    dir: &Path,
    action: &str,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    programs: Programs,
    give_up: &CancellationToken,
) -> Result<String, WorktreeError> {
    let mut command = match programs {
        Programs::Repositorys => {
            let mut command = as_the_persons(dir);
            command.args(args);
            command
        }
        Programs::Persons => command(dir, args).await?,
    };
    let output = until_stopped(&mut command, LeftRunning::Ends, give_up).await?;
    said(dir, action, ran(&output))
}
