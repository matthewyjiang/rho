//! The worktrees rho made that this process knows, by their folder: those it
//! added itself, and those the daemon's job records name, which it reads as
//! it starts. Where a session works says what applies to it: a folder of
//! worktrees stands for the folder it was asked for, whose project files
//! apply in it ([`original_of`]).
//!
//! Never read from the folder, which the agent in it writes. Nothing is
//! forgotten: a folder's name holds a random suffix, so no other gets it.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{PoisonError, RwLock},
};

use rho_protocol::SessionWorktree;

/// A worktree rho made, or a folder of them.
#[derive(Clone, Debug)]
struct Made {
    worktree: SessionWorktree,
    /// For a folder of worktrees, the repositories one was made of, by their
    /// place in it and in its origin; empty for a single worktree. The folder
    /// may hold others since.
    repos: Vec<PathBuf>,
}

/// Each by its folder.
static MADE: RwLock<BTreeMap<PathBuf, Made>> = RwLock::new(BTreeMap::new());

/// Keeps `worktree`, a folder with a worktree of each of `repos`, by their
/// place in it, or, with none, a worktree itself.
pub(crate) fn remember(worktree: &SessionWorktree, repos: &[PathBuf]) {
    let made = Made {
        worktree: worktree.clone(),
        repos: repos.to_vec(),
    };
    let mut all = MADE.write().unwrap_or_else(PoisonError::into_inner);
    all.insert(worktree.path.clone(), made);
}

/// The worktree rho made that `cwd` is in.
fn holding(cwd: &Path) -> Option<Made> {
    let all = MADE.read().unwrap_or_else(PoisonError::into_inner);
    cwd.ancestors().find_map(|folder| all.get(folder)).cloned()
}

/// The folder whose project files apply in `cwd`, whose repository is at
/// `git_root`, if it is in one, when rho made it a folder of worktrees: the
/// same place in the folder that was asked for. `None` in one of the
/// worktrees, or another repository in the folder, which has its own, and
/// anywhere else. A `.git` in the folder itself changes nothing: rho makes
/// none there.
pub(crate) fn original_of(cwd: &Path, git_root: Option<&Path>) -> Option<PathBuf> {
    let Made { worktree, repos } = holding(cwd)?;
    let folder = &worktree.path;
    if repos.is_empty() || git_root.is_some_and(|root| !folder.starts_with(root)) {
        return None;
    }
    let place = cwd.strip_prefix(folder).ok()?;
    // Joining an empty place would end the path with a separator.
    Some(match place.as_os_str().is_empty() {
        true => worktree.origin,
        false => worktree.origin.join(place),
    })
}

/// Whether `cwd`, whose repository is at `git_root`, is in a folder of
/// worktrees rho made, though not in one of them, that this process does not
/// know: another process made it, as for a `rho run` started in it, or the
/// job that named it is gone. An agent may have written what the folder holds
/// itself, and nobody can say which folder it stands for.
pub(crate) fn is_of_unknown_origin(cwd: &Path, git_root: Option<&Path>) -> bool {
    let Ok(rho_home) = crate::paths::rho_dir() else {
        return false;
    };
    let Ok(root) = super::canonical(&super::root(&rho_home)) else {
        return false;
    };
    let Some(name) = cwd.strip_prefix(&root).ok().and_then(|at| at.iter().next()) else {
        return false;
    };
    let folder = root.join(name);
    let in_a_worktree = git_root.is_some_and(|git_root| !folder.starts_with(git_root));
    // A single worktree's `.git` is a file; a repository made in the folder
    // has a directory.
    !in_a_worktree && !folder.join(".git").is_file() && holding(cwd).is_none()
}

#[cfg(test)]
#[path = "made_tests.rs"]
mod tests;
