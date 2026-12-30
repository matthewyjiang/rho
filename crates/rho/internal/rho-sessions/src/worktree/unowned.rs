//! Worktrees under rho's worktree directory that no daemon session owns:
//! those `rho run --worktree` added in the foreground, and those an agent
//! or a person added there with `git worktree add`. Cleanup checks them as
//! it does a session's, without a session to give one back to.

use std::path::{Path, PathBuf};

use futures_util::future::join_all;
use rho_protocol::SessionWorktree;
use tokio::sync::Semaphore;

use super::{
    canonical,
    folder::{in_git_dir, InFolder},
    identify, succeeded, Aside, Folder, Head, Unfit, WorktreeError,
};

/// A worktree, or a folder of them, no daemon session owns.
#[derive(Debug)]
pub struct Unowned {
    /// Its branch, or its commit when [`Self::detached`], and the
    /// repository's main checkout as its origin. For a folder of worktrees,
    /// what [`Self::of_folder`] makes of theirs.
    pub worktree: SessionWorktree,
    /// Whether it has a commit checked out on no branch.
    pub detached: bool,
}

impl Unowned {
    /// The folder at `path` that holds `worktrees`: with each branch, or
    /// commit, one of them has checked out, and as its origin the folder all
    /// their main checkouts are in, or are.
    fn of_folder(path: PathBuf, worktrees: &[InFolder]) -> Self {
        let mut heads: Vec<String> = worktrees
            .iter()
            .map(|worktree| match &worktree.head {
                Head::Branch { name, .. } => name.clone(),
                Head::Detached { commit } => short(commit),
            })
            .collect();
        heads.sort();
        heads.dedup();
        let mut origins = worktrees.iter().map(|worktree| worktree.origin.as_path());
        let first = origins.next().unwrap_or(&path);
        let origin = origins.fold(first, |shared, origin| {
            let holds = |above: &&Path| origin.starts_with(above);
            shared.ancestors().find(holds).unwrap_or(shared)
        });
        Self {
            detached: worktrees
                .iter()
                .all(|worktree| worktree.head.branch().is_none()),
            worktree: SessionWorktree {
                branch: heads.join(", "),
                origin: origin.to_owned(),
                path,
            },
        }
    }
}

/// `commit` as short as git shows one in a big repository.
fn short(commit: &str) -> String {
    commit.chars().take(12).collect()
}

/// Every git worktree directly under `root`, and every folder there that
/// holds some, but those in `owned`, which are canonical. A directory that
/// is neither, as a clone is not, stays out, and so does one git cannot
/// read, with a warning. Each is read under one of the `checks` permits.
pub async fn unowned(root: &Path, owned: &[&Path], checks: &Semaphore) -> Vec<Unowned> {
    let entries = match canonical(root).and_then(|root| {
        std::fs::read_dir(&root).map_err(|error| WorktreeError::Io { path: root, error })
    }) {
        Ok(entries) => entries,
        Err(WorktreeError::Io { error, .. }) if error.kind() == std::io::ErrorKind::NotFound => {
            // No worktree was ever added.
            return Vec::new();
        }
        Err(error) => {
            tracing::warn!(target: "rho_coding_agent::worktree::unowned",
                root = %root.display(),
                %error,
                "could not list the worktree directory; checking no worktree no session owns"
            );
            return Vec::new();
        }
    };
    let mut folders = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::worktree::unowned",
                    root = %root.display(),
                    %error,
                    "could not read an entry of the worktree directory; leaving it"
                );
                continue;
            }
        };
        let path = entry.path();
        // Not followed: a symlink there is none of rho's.
        let is_dir = match entry.file_type() {
            Ok(kind) => kind.is_dir(),
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::worktree::unowned",
                    path = %path.display(),
                    %error,
                    "could not tell what an entry of the worktree directory is; leaving it"
                );
                continue;
            }
        };
        // One set aside is being deleted, and one with a `.git` directory is
        // a repository of its own.
        if !is_dir
            || path.join(".git").is_dir()
            || owned.contains(&path.as_path())
            || Aside::is(&path)
        {
            continue;
        }
        folders.push(path);
    }
    join_all(folders.into_iter().map(|path| async move {
        let _permit = checks.acquire().await;
        let read = match path.join(".git").is_file() {
            // A linked worktree's `.git` is a file naming its admin directory.
            true => read(path.clone()).await.map(Some).map_err(Unfit::from),
            false => identify(&path).await.map(|folder| match folder {
                Folder::Worktrees(worktrees) => Some(Unowned::of_folder(path.clone(), &worktrees)),
                Folder::Worktree(..) | Folder::Leftover => None,
            }),
        };
        read.unwrap_or_else(|unfit| {
            tracing::warn!(target: "rho_coding_agent::worktree::unowned",
                path = %path.display(),
                ?unfit,
                "could not read a worktree no session owns; leaving it"
            );
            None
        })
    }))
    .await
    .into_iter()
    .flatten()
    .collect()
}

/// The main checkout of the repository whose shared Git directory is
/// `common`, or that directory when it is bare.
pub(super) async fn main_checkout(common: &Path) -> Result<PathBuf, WorktreeError> {
    let list = in_git_dir(common, ["worktree", "list", "--porcelain"]);
    let listed = succeeded(common, "worktree list", list).await?;
    // The main one comes first.
    Entry::parse(&listed)
        .path
        .ok_or_else(|| WorktreeError::Git {
            action: "worktree list".to_owned(),
            repository: common.to_owned(),
            detail: "git named no main worktree".to_owned(),
        })
}

/// The worktree at `path`, canonical.
pub async fn read(path: PathBuf) -> Result<Unowned, WorktreeError> {
    let malformed = |detail: &str| WorktreeError::Git {
        action: "worktree list".to_owned(),
        repository: path.clone(),
        detail: detail.to_owned(),
    };
    // One block per worktree, the main one first: `worktree <path>`, then
    // `HEAD <commit>`, then `branch refs/heads/<name>` or `detached`.
    let listed = succeeded(&path, "worktree list", ["worktree", "list", "--porcelain"]).await?;
    let mut blocks = listed.split("\n\n").map(Entry::parse);
    let origin = blocks
        .next()
        .and_then(|main| main.path)
        .ok_or_else(|| malformed("git named no main worktree"))?;
    let this = blocks
        .find(|entry| {
            entry
                .path
                .as_deref()
                .is_some_and(|listed| canonical(listed).is_ok_and(|listed| listed == path))
        })
        .ok_or_else(|| malformed("git does not list it"))?;
    let (branch, detached) = match (this.branch, this.head) {
        (Some(branch), _) => (branch.to_owned(), false),
        (None, Some(head)) => (short(head), true),
        (None, None) => return Err(malformed("git names neither its branch nor its commit")),
    };
    Ok(Unowned {
        worktree: SessionWorktree {
            branch,
            path,
            origin,
        },
        detached,
    })
}

/// One worktree as `git worktree list --porcelain` lists it.
struct Entry<'a> {
    path: Option<PathBuf>,
    head: Option<&'a str>,
    branch: Option<&'a str>,
}

impl<'a> Entry<'a> {
    fn parse(block: &'a str) -> Self {
        let field = |name: &str| {
            block
                .lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
        };
        Self {
            path: field("worktree").map(PathBuf::from),
            head: field("HEAD"),
            branch: field("branch")
                .map(|branch| branch.strip_prefix("refs/heads/").unwrap_or(branch)),
        }
    }
}
