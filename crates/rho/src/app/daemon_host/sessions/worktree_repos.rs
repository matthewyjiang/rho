//! Which repositories of a workspace in no repository a session's
//! worktree is a folder of (see `crate::worktree::add_repos`): those
//! `worktree_repos` names, or the one the workspace holds when it names
//! none. A workspace that holds several needs them named, since a worktree
//! of each of 30 repositories is gigabytes and rarely what was meant.

use std::path::{Path, PathBuf};

use rho_protocol::{ErrorCode, RpcError};

use crate::app::{
    daemon_host::machine_git::{Found, SEARCH_LIMIT},
    pull_requests::checkout::CutShort,
};

/// The repositories of a workspace in no repository, as `found` found
/// them, by their folders relative to it, and whether the search was cut
/// short among the folders, so there may be more, or, with none found, the
/// workspace may be in a repository; `None` when it is in one, which git
/// then reads.
pub(super) fn held(workspace: &Path, found: &Found) -> Option<(Vec<PathBuf>, bool)> {
    match found {
        Found::InRepo => None,
        Found::Folder { repos, cut_short } => {
            let folders = repos.iter().map(|repo| repo.folder.clone()).collect();
            let walking = matches!(cut_short, Some(CutShort::Walking));
            Some((relative_to(workspace, folders), walking))
        }
    }
}

/// `held`, folders in `workspace`, relative to it.
fn relative_to(workspace: &Path, held: Vec<PathBuf>) -> Vec<PathBuf> {
    held.into_iter()
        .filter_map(|folder| Some(folder.strip_prefix(workspace).ok()?.to_path_buf()))
        .collect()
}

/// The refusal to add a worktree in `workspace` with no repository named,
/// whose search was cut short.
pub(super) fn cut_short_unnamed(workspace: &Path) -> RpcError {
    RpcError::new(
        ErrorCode::SessionOpenFailed,
        format!(
            "{}; name those to add a worktree of in `worktree_repos`",
            cut(workspace)
        ),
    )
}

fn cut(workspace: &Path) -> String {
    format!(
        "could not open session in a worktree: the search for the repositories {} \
         holds stopped at its {}-second limit",
        workspace.display(),
        SEARCH_LIMIT.as_secs()
    )
}

/// The repositories of `held`, those `workspace` holds, that a session's
/// worktree is added of: those `named` names with `/` between their parts,
/// each once, in the order named, or the one it holds when it names none.
/// Holding several and naming none is refused, with their names. After a
/// search `cut_short`, those named are taken when it found each, but none
/// named can't say there is only one.
pub(super) fn chosen(
    workspace: &Path,
    held: &[PathBuf],
    cut_short: bool,
    named: &[String],
) -> Result<Vec<PathBuf>, RpcError> {
    let name = |folder: &Path| {
        folder
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
    };
    let names = || {
        let mut names: Vec<String> = held.iter().map(|folder| name(folder)).collect();
        names.sort();
        names.join(", ")
    };
    if named.is_empty() {
        if cut_short {
            return Err(cut_short_unnamed(workspace));
        }
        if let [one] = held {
            return Ok(vec![one.clone()]);
        }
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "{} holds {} repositories: {}; name those to add a worktree of in \
                 `worktree_repos`",
                workspace.display(),
                held.len(),
                names()
            ),
        ));
    }
    let mut repos: Vec<PathBuf> = Vec::with_capacity(named.len());
    for asked in named {
        let Some(folder) = held.iter().find(|folder| name(folder) == *asked) else {
            if cut_short {
                return Err(RpcError::new(
                    ErrorCode::SessionOpenFailed,
                    format!("{} before it found one at `{asked}`", cut(workspace)),
                ));
            }
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} holds no repository at `{asked}`; it holds {}",
                    workspace.display(),
                    names()
                ),
            ));
        };
        if !repos.contains(folder) {
            repos.push(folder.clone());
        }
    }
    Ok(repos)
}

#[cfg(test)]
#[path = "worktree_repos_tests.rs"]
mod tests;
