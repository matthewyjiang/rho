//! A session's workspace may be inside another linked checkout. Keep its
//! merge base while it exists, but don't depend on it for restoration.

use std::path::{Path, PathBuf};

use rho_protocol::SessionWorktree;

use super::{canonical, succeeded, unowned, WorktreeError};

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

struct Repository {
    root: PathBuf,
    admin: PathBuf,
    common: PathBuf,
}

async fn checkout(path: &Path) -> Result<Repository, WorktreeError> {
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

/// Resolve an operational copy only; reports and session identity keep the original workspace.
pub(crate) async fn for_prune(
    worktree: &SessionWorktree,
) -> Result<(SessionWorktree, PathBuf), WorktreeError> {
    let listed = unowned::read(worktree.path.clone()).await?;
    let child = checkout(&worktree.path).await?;
    if child.root != worktree.path
        || child.admin == child.common
        || child.common.starts_with(&child.root)
    {
        return Err(invalid(&worktree.path, "not a linked checkout"));
    }
    let mut resolved = worktree.clone();
    let missing = !present(&worktree.origin)?;
    if missing {
        resolved.origin = canonical(&listed.worktree.origin)?;
    }
    let base = checkout(&resolved.origin).await?;
    if base.root.starts_with(&child.root)
        || base.admin == child.admin
        || base.common != child.common
    {
        return Err(invalid(
            &resolved.origin,
            "not an independent checkout of the session's repository",
        ));
    }
    if missing && (base.root != resolved.origin || base.admin != child.common) {
        return Err(invalid(
            &resolved.origin,
            "not the repository's main checkout",
        ));
    }
    Ok((resolved, child.common))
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
