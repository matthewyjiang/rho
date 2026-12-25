//! What a search or read may see, and which places a scope stands for.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    folder_check::{self, Presence},
    index,
    workspace_scope::Workspace,
};

/// Which transcripts a search or read may see. Every scope except `Current`
/// excludes the current session, whose recent turns are usually still in context.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    #[default]
    Repo,
    Worktree,
    All,
    /// Only the current session, e.g. to recover turns compaction summarized away.
    Current,
}

/// The session that searches.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Caller<'a> {
    pub id: &'a str,
    pub cwd: &'a Path,
    /// Its additional workspace directories.
    pub added_dirs: &'a [PathBuf],
}

/// The places the caller's scopes stand for.
pub(super) struct Places {
    /// The caller's own folder, which `Worktree` means.
    pub own: Workspace,
    /// What `Repo` means, one for each [`Workspace::repo`]: the caller's own,
    /// then the `added` ones.
    pub repos: Vec<Workspace>,
    added: Added,
}

/// Whose repositories [`Places::repos`] names beside the caller's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Added {
    /// Those of the caller's additional directories.
    Own,
    /// Those of a session that started the caller, directly or not.
    Starter,
}

/// Where a search that found nothing looked.
#[derive(Debug, Serialize)]
pub(super) struct Searched {
    searched: Vec<String>,
    hint: &'static str,
}

impl Places {
    /// The places for a call with `scope` in session root `root`. Only
    /// `Repo` looks beyond the caller's folder: at the repositories its
    /// additional directories are in and, when neither they nor the folder
    /// are in any, at those of the nearest session up its starters that has
    /// one. An orchestrator in a folder of its own thus finds the work of
    /// its lead's repositories.
    pub fn resolve(root: &Path, caller: Caller<'_>, scope: Scope) -> anyhow::Result<Self> {
        let own = Workspace::resolve(caller.cwd);
        let mut added = Added::Own;
        let mut repos = vec![own.clone()];
        if scope == Scope::Repo {
            let mut found = repositories(caller.added_dirs);
            if found.is_empty() && !own.is_git() {
                found = starters_repositories(root, caller.id)?;
                if !found.is_empty() {
                    added = Added::Starter;
                }
            }
            for place in found {
                if repos.iter().all(|known| known.repo != place.repo) {
                    repos.push(place);
                }
            }
        }
        Ok(Self { own, repos, added })
    }

    /// What to say when a search of `scope` found nothing, so that it isn't
    /// taken for "never discussed"; `None` when no scope is wider.
    pub fn searched(&self, scope: Scope) -> Option<Searched> {
        let shown = |place: &Path| {
            crate::paths::display(&crate::paths::without_verbatim_prefix(place.to_path_buf()))
        };
        match scope {
            Scope::Repo => Some(Searched {
                searched: self
                    .repos
                    .iter()
                    .map(|place| match place.repo.parent() {
                        Some(checkout) if place.repo.ends_with(".git") => shown(checkout),
                        // A submodule's or a bare repository's Git folder is
                        // no folder a session works in.
                        _ => shown(&place.worktree),
                    })
                    .collect(),
                hint: match self.added {
                    Added::Starter => {
                        "repositories of the session that started this one; scope `all` is wider"
                    }
                    Added::Own => "scope `all` is wider",
                },
            }),
            Scope::Worktree => Some(Searched {
                searched: vec![shown(&self.own.worktree)],
                hint: "scope `all` is wider",
            }),
            Scope::All | Scope::Current => None,
        }
    }
}

/// The repositories `folders` are in. A folder that is gone, or whose disk
/// doesn't answer, counts as in none.
fn repositories(folders: &[PathBuf]) -> Vec<Workspace> {
    let looked = folder_check::look(folders.iter().map(PathBuf::as_path));
    folders
        .iter()
        .filter(|folder| looked.presence(folder) == Presence::Here)
        .map(|folder| Workspace::resolve(folder))
        .filter(Workspace::is_git)
        .collect()
}

/// The repositories of the nearest session that started session `id`,
/// directly or not, and works in one, going by its folder and additional
/// directories as the index has them now.
fn starters_repositories(root: &Path, id: &str) -> anyhow::Result<Vec<Workspace>> {
    let mut seen = HashSet::from([id.to_owned()]);
    let mut starter = index::workplace(root, id)?.and_then(|caller| caller.starter);
    // A session seen before means the starters run in a circle.
    while let Some(id) = starter.filter(|id| seen.insert(id.clone())) {
        let Some(workplace) = index::workplace(root, &id)? else {
            break;
        };
        let mut folders = vec![workplace.cwd];
        folders.extend(workplace.added_dirs);
        let found = repositories(&folders);
        if !found.is_empty() {
            return Ok(found);
        }
        starter = workplace.starter;
    }
    Ok(Vec::new())
}

#[cfg(test)]
#[path = "search_scope_tests.rs"]
mod tests;
