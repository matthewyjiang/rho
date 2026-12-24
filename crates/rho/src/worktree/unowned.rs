//! Worktrees under rho's worktree directory that no daemon session owns:
//! those `rho run --worktree` added in the foreground, and those an agent
//! or a person added there with `git worktree add`. Cleanup checks them as
//! it does a session's, without a session to give one back to.

use std::path::{Path, PathBuf};

use futures_util::future::join_all;
use rho_protocol::SessionWorktree;
use tokio::sync::Semaphore;

use super::{canonical, succeeded, Aside, WorktreeError};

/// A worktree no daemon session owns.
#[derive(Debug)]
pub(crate) struct Unowned {
    /// Its branch, or its commit when [`Self::detached`], and the
    /// repository's main checkout as its origin.
    pub(crate) worktree: SessionWorktree,
    /// Whether it has a commit checked out on no branch.
    pub(crate) detached: bool,
}

/// Every git worktree directly under `root` but those in `owned`, which
/// are canonical. A directory that is no linked worktree, as a clone is
/// not, stays out, and so does one git cannot read, with a warning. Each is
/// read under one of the `checks` permits.
pub(crate) async fn unowned(root: &Path, owned: &[&Path], checks: &Semaphore) -> Vec<Unowned> {
    let entries = match canonical(root).and_then(|root| {
        std::fs::read_dir(&root).map_err(|error| WorktreeError::Io { path: root, error })
    }) {
        Ok(entries) => entries,
        Err(WorktreeError::Io { error, .. }) if error.kind() == std::io::ErrorKind::NotFound => {
            // No worktree was ever added.
            return Vec::new();
        }
        Err(error) => {
            tracing::warn!(
                root = %root.display(),
                %error,
                "could not list the worktree directory; checking no worktree no session owns"
            );
            return Vec::new();
        }
    };
    let mut linked = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                tracing::warn!(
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
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "could not tell what an entry of the worktree directory is; leaving it"
                );
                continue;
            }
        };
        // A linked worktree's `.git` is a file naming its admin directory.
        // One set aside is being deleted.
        if !is_dir
            || !path.join(".git").is_file()
            || owned.contains(&path.as_path())
            || Aside::is(&path)
        {
            continue;
        }
        linked.push(path);
    }
    join_all(linked.into_iter().map(|path| async move {
        let _permit = checks.acquire().await;
        read(path.clone())
            .await
            .inspect_err(|error| {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "could not read a worktree no session owns; leaving it"
                );
            })
            .ok()
    }))
    .await
    .into_iter()
    .flatten()
    .collect()
}

/// The worktree at `path`, canonical.
pub(crate) async fn read(path: PathBuf) -> Result<Unowned, WorktreeError> {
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
        (None, Some(head)) => (head.chars().take(12).collect(), true),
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
