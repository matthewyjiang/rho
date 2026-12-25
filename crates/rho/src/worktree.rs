//! Session worktrees (#1673): a session that asks for one works in a git
//! worktree of its workspace's repository, on a new branch, so sessions
//! running at once in one repository never write the same files. The branch
//! starts from the `origin` remote's default branch, fetched first, or from
//! the repository's `HEAD`, as `git.worktree_from_remote` says ([`Start`]).
//! The worktree lives under the rho home's `worktrees` directory, never
//! inside the repository, and the session works at its workspace's place in
//! it.
//!
//! The daemon adds one for a session opened with
//! `SessionNewParams::worktree`, and a foreground `rho run --worktree` for
//! its own session. The daemon removes one of its sessions' worktrees once
//! it is clean and its origin's `HEAD`, or the remote's default branch, has
//! what it has checked out, however it was merged ([`survey`],
//! [`merge_of`]), keeping the branch, and adds it back at the commit it
//! removed when the session reopens ([`restore`]). It removes the other
//! worktrees under the directory the same way ([`unowned`]), and never adds
//! those back. It never removes one a process works in, one holding work
//! nobody merged, nor one `git worktree lock` locked.
//!
//! A folder there may also hold worktrees of several repositories, each at a
//! place of its own in it ([`Folder::Worktrees`]). It is removed, deleted and
//! added back whole: never one of them alone.
//!
//! A person can delete one of those too, after seeing what it loses:
//! [`survey`] says so, and [`Aside`] is where the folder goes meanwhile.

use std::{
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use rho_protocol::SessionWorktree;

use crate::{config::Config, process_tree::supervised_output};

mod aside;
mod bring_back;
mod folder;
mod forget;
mod left;
mod made;
mod mounts;
mod opening;
mod repos;
mod repository;
mod scan;
mod size;
mod squash;
mod unowned;

pub(crate) use aside::{is_held_open, remove_tree, Aside};
pub(crate) use bring_back::{on_no_branch, ToBringBack};
pub(crate) use folder::{identify, survey, Folder, Head, InFolder, Linked, Survey, Unfit};
pub(crate) use forget::{forget_all, NotForgotten};
pub(crate) use left::left_of;
pub(crate) use made::{project_files_of, prompt_lines, Kind, Made, ProjectFiles};
pub(crate) use opening::{is_opening_in, opening, Opening};
pub(crate) use repos::add_repos;
pub(crate) use repository::{
    for_restore, git_dir_of, holds_repositories, in_repository, lists, merge_origin,
    place_in_repository, present, tip_of,
};
pub(crate) use size::size;
pub(crate) use unowned::{read, unowned, Unowned};

/// The remote whose default branch [`Start::Remote`] starts from.
const REMOTE: &str = "origin";

/// How long [`Start::Remote`] waits on the remote, every git command that
/// asks it together, before starting from `HEAD`. Fetching one up-to-date
/// branch from GitHub took 0.2-1.0 s (rho, 28 MiB packed; rho-ui), and
/// `ls-remote --symref origin HEAD` 0.9 s, while a fetch from an unreachable host
/// was still waiting when killed at 30 s. Adding a worktree waits on the
/// remote this long at most.
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Where a new worktree's branch starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// The repository's `HEAD`, whatever its checkout has.
    Head,
    /// The [`REMOTE`]'s default branch, fetched first, so the worktree has
    /// what the remote has even when the checkout is behind. `HEAD` when the
    /// repository has no such remote, or it cannot be fetched within
    /// [`FETCH_TIMEOUT`] ([`Started::FellBack`]).
    Remote,
}

impl Start {
    /// The start `config` asks for.
    pub(crate) fn of(config: &Config) -> Self {
        match config.worktree_from_remote {
            true => Self::Remote,
            false => Self::Head,
        }
    }
}

/// What a worktree's branch started from, as the person who asked for it
/// is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Started {
    /// `HEAD`, as asked, or as [`Start::Remote`] in a repository with no
    /// [`REMOTE`].
    Head,
    /// The remote's default branch, as `origin/main`.
    Remote(String),
    /// `HEAD`, since the remote's default branch could not be fetched, for
    /// this reason.
    FellBack(String),
}

impl fmt::Display for Started {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Head => formatter.write_str("HEAD"),
            Self::Remote(branch) => formatter.write_str(branch),
            Self::FellBack(reason) => write!(
                formatter,
                "HEAD, since {REMOTE}'s default branch could not be fetched: {reason}"
            ),
        }
    }
}

/// How many worktrees the daemon checks at once: half the cores, so cleanup
/// leaves its live sessions the rest, but at least 2.
///
/// Each check runs its git commands one after another, nearly all CPU time
/// once the disk is cached. Receipt: the git commands for 85 worktrees of two
/// repositories took 10.7 s one at a time on a busy 24-core Linux machine,
/// 3.4 s at 4 at once, 2.5 s at 8, 1.6 s at 12, and no less at 16 or 24
/// (2026-12-22).
pub(crate) fn checks_at_once() -> usize {
    const MOST: usize = 12;
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    (cores / 2).clamp(2, MOST)
}

/// The directory under `rho_home` that holds session worktrees.
pub(crate) fn root(rho_home: &Path) -> PathBuf {
    rho_home.join("worktrees")
}

/// A worktree added for a session, and the directory in it the session
/// works in.
#[derive(Debug)]
pub(crate) struct Added {
    pub(crate) worktree: SessionWorktree,
    pub(crate) cwd: PathBuf,
    pub(crate) started: Started,
    /// Keeps the worktree from being deleted until its job names it.
    pub(crate) opening: Opening,
}

/// Why no worktree could be added, or used.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WorktreeError {
    #[error(
        "{} is not in a git repository, so no worktree can be added for it",
        .0.display()
    )]
    NotARepository(PathBuf),
    #[error("could not run git: {0}")]
    NoGit(#[source] std::io::Error),
    #[error("git {action} failed in {}: {detail}", repository.display())]
    Git {
        action: String,
        repository: PathBuf,
        detail: String,
    },
    #[error("could not access {}: {error}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        error: std::io::Error,
    },
    /// A worktree, or one of a folder of them, could not be added, and what
    /// `left` names of it, or of the others, could not be removed again.
    #[error("{error}; not all that was added could be removed: {left}")]
    Kept {
        left: String,
        #[source]
        error: Box<WorktreeError>,
    },
    /// What [`Made::discard`] could not remove of a folder of worktrees, or why
    /// a checkout stays in a place another one needs.
    #[error("{0}")]
    Left(String),
    /// Two of the repositories named for one folder of worktrees are
    /// checkouts of one, in which a worktree of each would make the same
    /// branch.
    #[error(
        "`{}` and `{}` in {} are checkouts of one repository, and a worktree of each would make \
         the same branch in it: name only one of them",
        one.display(),
        other.display(),
        workspace.display()
    )]
    SameRepository {
        workspace: PathBuf,
        one: PathBuf,
        other: PathBuf,
    },
    /// The daemon began to stop before every worktree was added.
    #[error("the daemon is stopping, so the rest of the worktrees were not added")]
    Stopping,
    /// The daemon answered a request for a worktree without one, as a
    /// daemon of a build before session worktrees does: it ignores the
    /// request and opens the session in the workspace itself.
    #[error(
        "the rho daemon opened the session without a worktree, as a daemon older than this rho does; \
         run `rho daemon restart` once its jobs finish, then try again"
    )]
    DaemonIgnored,
}

/// What one git command did.
enum Ran {
    /// It succeeded, printing this, trimmed.
    Succeeded(String),
    /// It failed, with exit code `code` (`None` when a signal ended it),
    /// saying `stderr`, trimmed.
    Failed { code: Option<i32>, stderr: String },
}

/// Whether the changes of the commit a worktree has checked out are merged,
/// as cleanup reads it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Merge {
    /// `base`, the `HEAD` of the checkout the worktree was added from or the
    /// remote's default branch, already has them, merged, rebased, or squashed
    /// in.
    Merged { base: String },
    /// `base` lacks some.
    Unmerged { base: String },
}

/// Adds a worktree under `root` for a session asked to work in
/// `workspace`, a canonical directory: of the repository `workspace` is in,
/// on a new branch from where `start` says. The worktree and its branch
/// share one name, the repository's directory name and a random suffix. If
/// adding it fails, neither is left, or the error says what is.
pub(crate) async fn add(
    root: &Path,
    workspace: &Path,
    start: Start,
) -> Result<Added, WorktreeError> {
    let toplevel = repository::toplevel(workspace).await?;
    let name = new_name(&toplevel);
    let branch = format!("rho/{name}");
    std::fs::create_dir_all(root).map_err(|error| WorktreeError::Io {
        path: root.to_path_buf(),
        error,
    })?;
    // Without the Windows verbatim prefix a rho home can carry, which git
    // cannot create directories under.
    let root = canonical(root)?;
    let path = root.join(&name);
    let opening = opening(&path);
    let (started, commit) = start_of(&toplevel, start).await;
    // Fails where something is, so undoing removes no folder it did not make.
    std::fs::create_dir(&path).map_err(|error| WorktreeError::Io {
        path: path.clone(),
        error,
    })?;
    let mut worktree = SessionWorktree {
        branch,
        path,
        origin: workspace.to_path_buf(),
    };
    let checked_out = check_out(&toplevel, &worktree.branch, &worktree.path, &commit).await;
    let placed = checked_out.and_then(|()| place_in(&worktree, &toplevel));
    let (canonical_path, cwd) = match placed {
        Ok(placed) => placed,
        // Git keeps a worktree it made when only a hook after the checkout
        // failed, and the branch when the checkout did.
        Err(error) => {
            let made = SessionWorktree {
                origin: toplevel,
                ..worktree.clone()
            };
            let left = repos::discard_new(&root, &worktree.path, std::iter::once(&made)).await;
            return Err(repos::and_left(error, &left));
        }
    };
    worktree.path = canonical_path;
    let made = Made {
        worktree: worktree.clone(),
        kind: Kind::Single,
    };
    made.remember();
    Ok(Added {
        worktree,
        cwd,
        started,
        opening,
    })
}

/// The canonical path of the new `worktree` of the repository at `toplevel`,
/// and the place in it of the workspace it was asked for; a directory git
/// does not track, such as an empty or ignored one, is made there.
fn place_in(
    worktree: &SessionWorktree,
    toplevel: &Path,
) -> Result<(PathBuf, PathBuf), WorktreeError> {
    let path = canonical(&worktree.path)?;
    let inside = worktree
        .origin
        .strip_prefix(toplevel)
        .map_err(|_| WorktreeError::Git {
            action: "rev-parse".to_owned(),
            repository: worktree.origin.clone(),
            detail: format!(
                "the repository root {} does not hold it",
                toplevel.display()
            ),
        })?;
    let cwd = match inside.as_os_str().is_empty() {
        true => path.clone(),
        false => path.join(inside),
    };
    std::fs::create_dir_all(&cwd).map_err(|error| WorktreeError::Io {
        path: cwd.clone(),
        error,
    })?;
    Ok((path, cwd))
}

/// A name for a new worktree, or folder of them, of `folder`: its own and a
/// random suffix, so that no two are the same.
fn new_name(folder: &Path) -> String {
    let name = folder.file_name().map(|name| name.to_string_lossy());
    format!(
        "{}-{}",
        branch_safe(&name.unwrap_or_default()),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    )
}

/// Adds a worktree of `repository` at `path`, on the new `branch` at
/// `commit`.
async fn check_out(
    repository: &Path,
    branch: &str,
    path: &Path,
    commit: &str,
) -> Result<(), WorktreeError> {
    // A commit, not the remote branch's name, so the new branch tracks
    // nothing: a push never lands on the remote's default branch.
    let args: [&OsStr; 6] = [
        "worktree".as_ref(),
        "add".as_ref(),
        "-b".as_ref(),
        branch.as_ref(),
        path.as_os_str(),
        commit.as_ref(),
    ];
    let action = format!("worktree add {} on branch {branch}", path.display());
    succeeded(repository, &action, args).await.map(drop)
}

/// Where a new worktree of the repository at `toplevel` starts, as `start`
/// says, and the commit, or `HEAD`, to add it at.
async fn start_of(toplevel: &Path, start: Start) -> (Started, String) {
    start_by(toplevel, start, tokio::time::Instant::now() + FETCH_TIMEOUT).await
}

/// [`start_of`], giving up the fetch at `deadline`, as several fetches
/// share one [`FETCH_TIMEOUT`].
async fn start_by(
    toplevel: &Path,
    start: Start,
    deadline: tokio::time::Instant,
) -> (Started, String) {
    let head = || "HEAD".to_owned();
    match start {
        Start::Head => (Started::Head, head()),
        // Giving up kills the git commands still asking the remote.
        Start::Remote => match tokio::time::timeout_at(deadline, fetch_tip(toplevel)).await {
            Ok(Ok(Some(tip))) => (Started::Remote(tip.label), tip.commit),
            Ok(Ok(None)) => (Started::Head, head()),
            Ok(Err(error)) => (Started::FellBack(error.to_string()), head()),
            Err(_) => {
                let secs = FETCH_TIMEOUT.as_secs();
                let reason = format!("{REMOTE} did not answer within {secs} seconds");
                (Started::FellBack(reason), head())
            }
        },
    }
}

/// The commit the [`REMOTE`]'s default branch is at, as far as a repository
/// has it.
struct RemoteTip {
    /// The branch, as `origin/main`.
    label: String,
    commit: String,
}

/// Fetches the [`REMOTE`]'s default branch into `repository`, recording it
/// as `origin/HEAD`, and returns its tip; `None` when the repository has no
/// such remote. The remote names its default each time, since git never
/// moves a recorded `origin/HEAD` when the remote's moves. When the fetch
/// fails but the repository has the whole commit the remote named, that
/// commit is used: a fetch that loses a ref's lock to another process, or
/// runs while a worktree is being added, fails after its objects arrive. Any
/// other failure is an error, never a stale commit.
async fn fetch_tip(repository: &Path) -> Result<Option<RemoteTip>, WorktreeError> {
    let remotes = succeeded(repository, "remote", ["remote"]).await?;
    if !remotes.lines().any(|remote| remote == REMOTE) {
        return Ok(None);
    }
    let listed = supervised(
        repository,
        "ls-remote",
        ["ls-remote", "--symref", REMOTE, "HEAD"],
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
    let commit = match fetch_branch(repository, branch).await {
        // The remote may have moved since it named its commit.
        Ok(()) => tracked_tip(repository, branch)
            .await?
            .ok_or_else(|| no_default(repository))?,
        Err(error) if has_all_of(repository, commit).await? => {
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
    if let Err(error) = succeeded(repository, "symbolic-ref", record).await {
        tracing::warn!(%error, "could not record the remote's default branch");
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
async fn has_all_of(repository: &Path, commit: &str) -> Result<bool, WorktreeError> {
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
    match supervised(repository, "rev-list", walk).await {
        Ok(_) => Ok(true),
        Err(WorktreeError::Git { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Fetches the [`REMOTE`]'s `branch` into its remote-tracking ref, leaving
/// `FETCH_HEAD` and submodules alone.
async fn fetch_branch(repository: &Path, branch: &str) -> Result<(), WorktreeError> {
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
    supervised(repository, "fetch", fetch).await.map(drop)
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
async fn remote_tip(repository: &Path) -> Result<Option<RemoteTip>, WorktreeError> {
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

/// Whether the `HEAD` of `origin`, a worktree's, or the remote's default
/// branch, as last fetched, has the changes of `commit`, which the worktree
/// has checked out.
pub(crate) async fn merge_of(origin: &Path, commit: &str) -> Result<Merge, WorktreeError> {
    // One commit for every check, though the origin's `HEAD` moves meanwhile.
    let named = ["rev-parse", "HEAD", "--abbrev-ref", "HEAD"];
    let named = succeeded(origin, "rev-parse", named).await?;
    let Some((base_commit, branch)) = named.split_once('\n') else {
        return Err(WorktreeError::Git {
            action: "rev-parse".to_owned(),
            repository: origin.to_owned(),
            detail: "git did not name the commit and branch checked out".to_owned(),
        });
    };
    let base = match branch {
        // A detached `HEAD`, which only its commit names.
        "HEAD" => succeeded(origin, "rev-parse", ["rev-parse", "--short", base_commit]).await?,
        branch => branch.to_owned(),
    };
    if has_changes_of(origin, base_commit, commit).await? {
        return Ok(Merge::Merged { base });
    }
    // A worktree started from the remote, or merged there, while the
    // checkout stayed behind.
    if let Some(tip) = remote_tip(origin)
        .await?
        .filter(|tip| tip.commit != base_commit)
    {
        if has_changes_of(origin, &tip.commit, commit).await? {
            let base = tip.label;
            return Ok(Merge::Merged { base });
        }
    }
    Ok(Merge::Unmerged { base })
}

/// Whether `base` already has the changes of `commit`, both full commit
/// IDs in the repository at `dir`: it contains `commit`, as after a
/// fast-forward or a merge commit; it has a commit with the same patch as
/// each of `commit`'s own, as after a rebase merge or cherry-picks; or merging
/// `commit` into it would change nothing, as after a squash merge; or one
/// of its commits since `commit` forked makes `commit`'s changes at once,
/// as the squash commit of a merge does once `base` edited them again.
async fn has_changes_of(dir: &Path, base: &str, commit: &str) -> Result<bool, WorktreeError> {
    let fork = answered(dir, "merge-base", ["merge-base", base, commit]).await?;
    if fork.as_deref() == Some(commit) {
        return Ok(true);
    }
    // Whether `base` has commits `commit` lacks. With none, as when the
    // checkout is behind the branch, no commit there can match a patch or be
    // the squash commit, so only the tree check can find the changes, and no
    // patches need printing, which take longest for a branch far ahead.
    let base_moved = fork.as_deref() != Some(base);
    // One line for each commit `base` lacks, merge commits left out: `-`
    // when `base` has one with the same patch, `+` when not. Unlike the
    // tree check below, it still matches once `base` edits those lines
    // again. A merge commit can add changes of its own, as a resolved
    // conflict does, which no patch here shows, so only a branch without
    // one is checked this way.
    let range = format!("{base}..{commit}");
    let merges = ["rev-list", "--merges", "--max-count=1", range.as_str()];
    if base_moved && succeeded(dir, "rev-list", merges).await?.is_empty() {
        let cherry = succeeded(dir, "cherry", ["cherry", base, commit]).await?;
        if !cherry.is_empty() && cherry.lines().all(|line| line.starts_with('-')) {
            return Ok(true);
        }
    }
    // The tree merging `commit` into `base` makes, without touching any
    // checkout: `base`'s own when `base` has every change. Unlike patches,
    // it still matches when `base` changed lines next to them first, as
    // the squash commit of a branch behind its base does. Exit 1 is a
    // conflict.
    let merge = ["merge-tree", "--write-tree", base, commit];
    match answered(dir, "merge-tree", merge).await {
        Ok(Some(tree)) => {
            let base_tree = format!("{base}^{{tree}}");
            let base_tree = succeeded(dir, "rev-parse", ["rev-parse", base_tree.as_str()]).await?;
            if tree.lines().next() == Some(base_tree.as_str()) {
                return Ok(true);
            }
        }
        Ok(None) => {}
        // As on a git before 2.38, which has no `--write-tree`, or for
        // unrelated histories: the squash commit check below still runs.
        Err(error) => {
            tracing::warn!(
                %error,
                "could not merge a worktree's branch in memory (it needs git 2.38 or later)"
            );
        }
    }
    // Unrelated histories, or nothing a squash commit could be among.
    let Some(fork) = fork.filter(|_| base_moved) else {
        return Ok(false);
    };
    // A squash merge `base` edited again since, so merging conflicts.
    match squash::squashed_into(dir, &fork, base, commit).await {
        Ok(squashed) => Ok(squashed),
        // As on a git before 2.28, which has no `--no-relative`: the
        // worktree reads as unmerged and stays.
        Err(error) => {
            tracing::warn!(%error, "could not look for a worktree branch's squash commit");
            Ok(false)
        }
    }
}

/// When the checkout whose admin directory is `admin` last moved.
fn moved_at(admin: &Path) -> Option<std::time::SystemTime> {
    [admin.join("HEAD"), admin.join("logs/HEAD")]
        .iter()
        .filter_map(|file| {
            std::fs::metadata(file)
                .and_then(|meta| meta.modified())
                .ok()
        })
        .max()
}

/// Removes `worktree` with `git worktree remove`, which refuses one with
/// uncommitted or untracked changes, and keeps its branch.
pub(crate) async fn remove(worktree: &SessionWorktree) -> Result<(), WorktreeError> {
    let args: [&OsStr; 3] = [
        "worktree".as_ref(),
        "remove".as_ref(),
        worktree.path.as_os_str(),
    ];
    succeeded(&worktree.origin, "worktree remove", args)
        .await
        .map(drop)
}

/// Removes a worktree [`add`] just added and nothing has used, and its
/// branch, which holds nothing but its start: for a run that failed to
/// start in it.
pub(crate) async fn discard(worktree: &SessionWorktree) -> Result<(), WorktreeError> {
    remove(worktree).await?;
    let args: [&OsStr; 3] = ["branch".as_ref(), "-D".as_ref(), worktree.branch.as_ref()];
    succeeded(&worktree.origin, "branch -D", args)
        .await
        .map(drop)
}

/// What [`restore`] checks out in the worktree it adds back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Checkout {
    /// Its branch, made again at the commit when someone deleted it.
    Branch,
    /// The commit alone, as when its branch is checked out elsewhere.
    Detached,
}

/// Adds `worktree` back where it was after cleanup or a delete removed it with
/// `commit` checked out, as `checkout` says, and makes `cwd`, the session's
/// directory in it, when git does not track it. When git no longer has
/// `commit`, as once a squash-merged branch is deleted and git collects
/// what only it held, it starts from the origin's `HEAD`, which [`merge_of`]
/// found has its changes while the origin stays on the branch it checked,
/// unless only the remote's default branch had them: then the worktree
/// comes back without them, and they stay on the remote.
pub(crate) async fn restore(
    worktree: &SessionWorktree,
    commit: &str,
    cwd: &Path,
    checkout: Checkout,
) -> Result<(), WorktreeError> {
    let origin = &worktree.origin;
    let add = add_back(
        origin,
        /*git_dir*/ None,
        &worktree.branch,
        commit,
        &worktree.path,
        checkout,
    )
    .await?;
    let args = bring_back::ADD_LOCKED.map(OsString::from).into_iter();
    succeeded(origin, "worktree add", args.chain(add.args)).await?;
    let unlock = ["worktree", "unlock"].map(OsStr::new).into_iter();
    let unlock = unlock.chain([worktree.path.as_os_str()]);
    succeeded(origin, "worktree unlock", unlock).await?;
    std::fs::create_dir_all(cwd).map_err(|error| WorktreeError::Io {
        path: cwd.to_path_buf(),
        error,
    })
}

/// How `git worktree add` adds a worktree back.
struct AddBack {
    /// What to pass it, after its options.
    args: Vec<OsString>,
    /// What it then checks out.
    commit: String,
}

/// How to add back a worktree of the repository at `origin` as [`restore`]
/// says. Git is told that the repository is `git_dir` when that is given,
/// and else finds it.
async fn add_back(
    origin: &Path,
    git_dir: Option<&Path>,
    branch: &str,
    commit: &str,
    path: &Path,
    checkout: Checkout,
) -> Result<AddBack, WorktreeError> {
    let told = |args: &[&str]| match git_dir {
        Some(git_dir) => folder::in_git_dir(git_dir, args),
        None => args.iter().map(OsString::from).collect(),
    };
    let commit_of = |name: &str| {
        let object = format!("{name}^{{commit}}");
        let verify = told(&["rev-parse", "--verify", "--quiet", &object]);
        answered(origin, "rev-parse", verify)
    };
    let commit = match commit_of(commit).await? {
        Some(commit) => commit,
        None => {
            let head = succeeded(origin, "rev-parse", told(&["rev-parse", "HEAD"])).await?;
            tracing::warn!(
                %branch,
                missing = %commit,
                %head,
                "git no longer has the commit a session worktree was removed at; \
                 adding it back at the origin's HEAD"
            );
            head
        }
    };
    let path = path.as_os_str().to_owned();
    Ok(match checkout {
        Checkout::Branch => match commit_of(&format!("refs/heads/{branch}")).await? {
            Some(tip) => AddBack {
                args: vec![path, branch.into()],
                commit: tip,
            },
            // Deleted since, as merged branches often are.
            None => AddBack {
                args: vec!["-b".into(), branch.into(), path, commit.clone().into()],
                commit,
            },
        },
        Checkout::Detached => AddBack {
            args: vec!["--detach".into(), path, commit.clone().into()],
            commit,
        },
    })
}

/// Refuses a session opened for a request that `asked` for a worktree
/// when it came back without one (see [`WorktreeError::DaemonIgnored`]),
/// before anything runs in it.
pub(crate) fn require(asked: bool, opened: Option<&SessionWorktree>) -> Result<(), WorktreeError> {
    match (asked, opened) {
        (true, None) => Err(WorktreeError::DaemonIgnored),
        (true, Some(_)) | (false, _) => Ok(()),
    }
}

/// How the daemon cleans up a session's worktree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Removal {
    /// As its session's: once it is clean and merged, keeping the branch,
    /// and adds it back when the session reopens.
    Daemon,
    /// As one no session owns, a foreground run's or a subagent's: also
    /// only once unused for a day, and never adds it back.
    Unowned,
}

impl Removal {
    /// When rho removes a worktree cleaned up this way, as a person is told.
    pub(crate) fn describe(self) -> &'static str {
        match self {
            Self::Daemon => "rho removes it once it is clean and merged, and keeps the branch",
            Self::Unowned => {
                "rho removes it once it is clean, merged, and unused for a day, and keeps the branch"
            }
        }
    }
}

/// What a run tells the person where its session works, as `rho run
/// --worktree` prints it.
pub(crate) fn hint(worktree: &SessionWorktree, removal: Removal) -> String {
    format!(
        "the session works in worktree {} on branch {}; {}",
        worktree.path.display(),
        worktree.branch,
        removal.describe()
    )
}

/// The output of `git args` in `dir`, or its failure as `action` there.
async fn succeeded(
    dir: &Path,
    action: &str,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Result<String, WorktreeError> {
    match git(dir, args, &[]).await? {
        Ran::Succeeded(stdout) => Ok(stdout),
        Ran::Failed { stderr, .. } => Err(WorktreeError::Git {
            action: action.to_owned(),
            repository: dir.to_path_buf(),
            detail: stderr,
        }),
    }
}

/// The output of `git args` in `dir`, or `None` when git answers no with
/// exit 1, as `merge-base` and `rev-parse --verify --quiet`
/// do; any other failure is one as `action` there.
async fn answered(
    dir: &Path,
    action: &str,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Result<Option<String>, WorktreeError> {
    match git(dir, args, &[]).await? {
        Ran::Succeeded(stdout) => Ok(Some(stdout)),
        Ran::Failed { code: Some(1), .. } => Ok(None),
        Ran::Failed { stderr, .. } => Err(WorktreeError::Git {
            action: action.to_owned(),
            repository: dir.to_path_buf(),
            detail: stderr,
        }),
    }
}

/// [`succeeded`] for a git command that must not outlive its caller, as one
/// that asks a remote, so may wait on the network or on a person. It runs in
/// a process tree of its own, which on Unix has no terminal, so ssh cannot
/// stop it asking for a passphrase or a host key; dropping the future kills
/// the whole tree, ssh included.
async fn supervised(
    dir: &Path,
    action: &str,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Result<String, WorktreeError> {
    let mut command = command(dir, args, &[]);
    let output = supervised_output(&mut command)
        .await
        .map_err(WorktreeError::NoGit)?;
    match ran(&output) {
        Ran::Succeeded(stdout) => Ok(stdout),
        Ran::Failed { stderr, .. } => Err(WorktreeError::Git {
            action: action.to_owned(),
            repository: dir.to_path_buf(),
            detail: stderr,
        }),
    }
}

/// Runs `git args` in `dir` with `env` set.
async fn git(
    dir: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    env: &[(&str, &str)],
) -> Result<Ran, WorktreeError> {
    let output = command(dir, args, env)
        .output()
        .await
        .map_err(WorktreeError::NoGit)?;
    Ok(ran(&output))
}

/// The command for `git args` in `dir` with `env` set, outside any
/// repository the caller's environment names.
fn command(
    dir: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    env: &[(&str, &str)],
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("git");
    for name in crate::git::LOCATION_ENV {
        command.env_remove(name);
    }
    // Its stdin is no terminal: git fails rather than asking for a
    // username or password.
    command.env("GIT_TERMINAL_PROMPT", "0");
    command
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null());
    command
}

fn ran(output: &std::process::Output) -> Ran {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if output.status.success() {
        Ran::Succeeded(text(&output.stdout))
    } else {
        Ran::Failed {
            code: output.status.code(),
            stderr: text(&output.stderr),
        }
    }
}

fn canonical(path: &Path) -> Result<PathBuf, WorktreeError> {
    crate::paths::canonicalize(path).map_err(|error| WorktreeError::Io {
        path: path.to_path_buf(),
        error,
    })
}

/// `name` as one component of a branch and directory name: ASCII letters,
/// digits, `_`, and `-`, every other character `-`.
fn branch_safe(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|char| match char {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' => char,
            _ => '-',
        })
        .collect();
    if safe.is_empty() {
        "repository".to_owned()
    } else {
        safe
    }
}

#[cfg(test)]
#[path = "worktree_tests.rs"]
mod tests;
