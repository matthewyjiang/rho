//! The worktrees rho made that this process knows, by their folder: those it
//! added itself, and those the daemon's job records name, which it reads as
//! it starts. Where a session works says what applies to it: a folder of
//! worktrees stands for the folder it was asked for, whose project files
//! apply in it ([`project_files_of`]), and the agent is told what it works in
//! ([`prompt_lines`]).
//!
//! Never read from the folder, which the agent in it writes. Nothing is
//! forgotten: a folder's name holds a random suffix, so no other gets it.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{PoisonError, RwLock},
};

use rho_protocol::{RepositoryWorktree, SessionWorktree};
use serde::{Deserialize, Serialize};

use super::{
    canonical, folder::admin_named_by, repository::dot_git_named_by, succeeded, tip_of, toplevel,
    WorktreeError,
};

/// A worktree rho made, or a folder of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Made {
    pub(crate) worktree: SessionWorktree,
    pub(crate) kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Single,
    /// The repositories it was made of a worktree of each of; empty when rho
    /// recorded none. The folder may hold others since.
    Folder(Vec<Placed>),
}

/// A repository a folder of worktrees has one of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Placed {
    /// The canonical top of the repository, or of the worktree of it that
    /// was named.
    pub(crate) repository: PathBuf,
    /// Where its worktree is in the folder.
    pub(crate) place: PathBuf,
}

/// The one of `repos` that `workspace` is in, the innermost.
pub(crate) fn own_of<'a>(workspace: &Path, repos: &'a [Placed]) -> Option<&'a Placed> {
    repos
        .iter()
        .filter(|repo| workspace.starts_with(&repo.repository))
        .max_by_key(|repo| repo.repository.components().count())
}

/// Whose project files apply in a directory, as rho recorded it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ProjectFiles {
    /// Its own.
    Own,
    /// Those of this one, for which a folder of worktrees stands.
    Of(PathBuf),
    /// Not its own, which an agent may have written, and rho can't say whose:
    /// another process made the folder of worktrees, as for a `rho run`
    /// started in it, or the job that named it is gone, or it was made for a
    /// folder in one of the repositories, whose worktree has those.
    Unknown,
}

/// Each by its folder.
static MADE: RwLock<BTreeMap<PathBuf, Made>> = RwLock::new(BTreeMap::new());

impl Made {
    /// `worktree`, which a job recorded as made of `repos`. A record that
    /// names none is a single worktree's, or of a folder of them by a rho
    /// that did not record them yet. Git says which while it is there, else
    /// its origin does: only a folder's is in no repository. `None` when
    /// neither can tell now.
    pub(crate) fn recorded(worktree: SessionWorktree, repos: Vec<Placed>) -> Option<Self> {
        let SessionWorktree { path, origin, .. } = &worktree;
        let single = if !repos.is_empty() {
            false
        } else if is_linked_from_outside(path) {
            true
        } else if origin.is_dir() {
            !path.is_dir() && crate::workspace::git_root(origin).is_some()
        } else {
            return None;
        };
        let kind = match single {
            true => Kind::Single,
            false => Kind::Folder(repos),
        };
        Some(Self { worktree, kind })
    }

    /// What a job records of [`Self::kind`], for [`Self::recorded`].
    pub(crate) fn repos(&self) -> &[Placed] {
        match &self.kind {
            Kind::Single => &[],
            Kind::Folder(repos) => repos,
        }
    }

    /// Each worktree rho made in it, or it alone, with the repository it is
    /// of.
    pub(crate) async fn each(&self) -> Result<Vec<RepositoryWorktree>, WorktreeError> {
        let SessionWorktree {
            path,
            origin,
            branch,
        } = &self.worktree;
        let of =
            |repository: PathBuf, path| RepositoryWorktree::new(repository, path, branch.clone());
        Ok(match &self.kind {
            Kind::Single => vec![of(toplevel(origin).await?, path.clone())],
            Kind::Folder(repos) => repos
                .iter()
                .map(|repo| of(repo.repository.clone(), path.join(&repo.place)))
                .collect(),
        })
    }

    /// Has this process know it from now on.
    pub(crate) fn remember(self) {
        let mut all = MADE.write().unwrap_or_else(PoisonError::into_inner);
        all.insert(self.worktree.path.clone(), self);
    }

    /// Whether a branch rho made for it has commits that no other ref of its
    /// repository has, nor what the repository has checked out, from which it
    /// may have started. Wherever the worktree is now: it may have left it.
    pub(crate) async fn has_commits(&self) -> Result<bool, WorktreeError> {
        let SessionWorktree { origin, branch, .. } = &self.worktree;
        let origins = match &self.kind {
            Kind::Single => vec![origin.clone()],
            Kind::Folder(repos) => repos.iter().map(|repo| repo.repository.clone()).collect(),
        };
        let made = format!("refs/heads/{branch}");
        let but = format!("--exclude={made}");
        for origin in origins {
            if tip_of(&origin, branch).await?.is_none() {
                continue;
            }
            // Else `--all` has the new worktree's own `HEAD`.
            let own = ["rev-list", "--count", "--single-worktree", &made];
            let args = own.into_iter().chain(["--not", &but, "--all"]);
            if succeeded(&origin, "rev-list", args).await? != "0" {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Removes it and its branches, which hold nothing but their start, for
    /// a session or run it was just added for that could not start in it.
    pub(crate) async fn discard(&self) -> Result<(), WorktreeError> {
        match &self.kind {
            Kind::Single => super::discard(&self.worktree).await,
            Kind::Folder(repos) => super::repos::discard_repos(&self.worktree, repos).await,
        }
    }
}

/// The worktree rho made that `cwd` is in.
fn holding(cwd: &Path) -> Option<Made> {
    let all = MADE.read().unwrap_or_else(PoisonError::into_inner);
    cwd.ancestors().find_map(|folder| all.get(folder)).cloned()
}

/// Whose project files apply in `cwd`. In a folder of worktrees rho made,
/// those of the same place in the folder that was asked for, unless that is in
/// one of the repositories ([`ProjectFiles::Unknown`]); in one of the
/// worktrees, or another repository in the folder, and anywhere else, its own.
/// A `.git` in the folder itself changes nothing: rho makes none there.
pub(crate) fn project_files_of(cwd: &Path) -> ProjectFiles {
    let Some(Made { worktree, kind }) = holding(cwd) else {
        return unrecorded(cwd).unwrap_or(ProjectFiles::Own);
    };
    if kind == Kind::Single || in_repository_below(&worktree.path, cwd) {
        return ProjectFiles::Own;
    }
    if matches!(&kind, Kind::Folder(repos) if own_of(&worktree.origin, repos).is_some()) {
        return ProjectFiles::Unknown;
    }
    ProjectFiles::Of(match cwd.strip_prefix(&worktree.path) {
        // Joining an empty place would end the path with a separator.
        Ok(place) if !place.as_os_str().is_empty() => worktree.origin.join(place),
        Ok(_) | Err(_) => worktree.origin,
    })
}

/// [`project_files_of`] `cwd` in a folder in this process's rho home's
/// directory for worktrees that no record names; `None` anywhere else.
fn unrecorded(cwd: &Path) -> Option<ProjectFiles> {
    let root = canonical(&super::root(&crate::paths::rho_dir().ok()?)).ok()?;
    // As it was typed, for a `rho run` in it; one that is gone, as written.
    let cwd = canonical(cwd).unwrap_or_else(|_| cwd.to_owned());
    let folder = root.join(cwd.strip_prefix(&root).ok()?.iter().next()?);
    let own = in_repository_below(&folder, &cwd) || is_linked_from_outside(&folder);
    Some(match own {
        true => ProjectFiles::Own,
        false => ProjectFiles::Unknown,
    })
}

/// Whether `cwd`, in `folder`, is in a repository of its own there, below the
/// folder itself.
fn in_repository_below(folder: &Path, cwd: &Path) -> bool {
    crate::workspace::git_root(cwd).is_some_and(|root| root != folder && root.starts_with(folder))
}

/// Whether `dir`, canonical, is a worktree git keeps in a repository outside
/// it, as rho adds a single one: its `.git` file and git's record of it name
/// each other. Files in `dir` alone can't say so.
fn is_linked_from_outside(dir: &Path) -> bool {
    let Ok(Some(admin)) = admin_named_by(dir) else {
        return false;
    };
    let named = dot_git_named_by(&admin).and_then(|named| canonical(named.parent()?).ok());
    !admin.starts_with(dir) && named.as_deref() == Some(dir)
}

/// What the instructions of an agent that works in `cwd` say of the worktree
/// rho made that it is in, if it is in one: which, on what branch, and what
/// it must leave alone. The same on every open, so the prompt cache holds.
pub(crate) fn prompt_lines(cwd: &Path) -> Option<String> {
    let Made { worktree, kind } = holding(cwd)?;
    let [path, origin] = [&worktree.path, &worktree.origin].map(|at| crate::paths::prompt_data(at));
    let branch = &worktree.branch;
    let Kind::Folder(repos) = kind else {
        return Some(format!(
            "{path} is a git worktree rho added for this work, on the new branch `{branch}`. It was added from {origin}: edit nothing there.\n"
        ));
    };
    let named: Vec<String> = repos
        .iter()
        .map(|repo| {
            let [place, repository] =
                [&repo.place, &repo.repository].map(|at| crate::paths::prompt_data(at));
            format!("{place} from {repository}")
        })
        .collect();
    let named = match named.is_empty() {
        true => format!(". They were added from the same places in {origin}"),
        false => format!(": {}", named.join(", ")),
    };
    // One that works in one of them would not get at another added beside it.
    let another = match own_of(&worktree.origin, &repos) {
        Some(_) => "",
        None => " To change another one, add a worktree of it here first, with `git worktree add`.",
    };
    Some(format!(
        "{path} holds git worktrees rho added for this work, each on the new branch `{branch}`{named}. Edit nothing in the repositories they were added from.{another}\n"
    ))
}

#[cfg(test)]
#[path = "made_tests.rs"]
mod tests;
