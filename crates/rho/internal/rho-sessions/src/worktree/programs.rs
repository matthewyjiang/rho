//! Which programs git starts for a worktree. A checkout runs filters and
//! hooks, a fetch its transport, and a repository's own settings can name any
//! of them. For a worktree nobody asked for in person, those that only the
//! repository names stay off ([`Allowed`]), and so they do in every check and
//! removal of rho's own.
//!
//! A checkout without a filter it needs would hold other bytes than the
//! person's own, so git is told that the filter is required: it then stops,
//! and rho takes the worktree away and says what is missing
//! ([`WorktreeError::NeedsPrograms`]).

use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

use super::{settings::Without, succeeded, WorktreeError};

/// The commands that only read names, refs or settings: they start nothing
/// but, in a partial clone, a fetch of what is missing, which is off.
const READS: [&str; 8] = [
    "config",
    "for-each-ref",
    "ls-files",
    "merge-base",
    "patch-id",
    "remote",
    "rev-list",
    "rev-parse",
];

/// Who lets git start the programs that only a repository's own settings name,
/// for a worktree rho adds there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allowed {
    /// The person: they ask for the worktree themselves, or its session may
    /// run any program.
    All,
    /// The person, for the project it is opened in: they trust projects'
    /// hooks. It counts only for settings in the `.git` folder at the top of
    /// that project's checkout.
    Project,
    /// Nobody.
    Nothing,
}

impl Allowed {
    /// Whose programs git starts in the checkout `path` is in.
    pub(super) async fn in_checkout(self, path: &Path) -> Programs {
        match self {
            Self::All => Programs::Repositorys,
            Self::Project if own_git_folder(path).await => Programs::Repositorys,
            Self::Project | Self::Nothing => Programs::Persons,
        }
    }

    /// Whose programs git starts in a repository that is not itself the
    /// project the session is opened in, but in a folder of it.
    pub(super) fn below_project(self) -> Programs {
        match self {
            Self::All => Programs::Repositorys,
            Self::Project | Self::Nothing => Programs::Persons,
        }
    }
}

/// Whether the settings of the checkout `path` is in lie in a `.git` folder at
/// its top. They don't in a folder laid out as a bare repository, which a
/// clone of another repository can bring with it, nor where a `.git` file
/// leads elsewhere, as in a linked worktree or a submodule.
async fn own_git_folder(path: &Path) -> bool {
    // Asked so that git before 2.31 answers too.
    let args = ["rev-parse", "--show-toplevel", "--absolute-git-dir"];
    let answer = match succeeded(path, "rev-parse", args).await {
        Ok(answer) => answer,
        Err(error) => {
            tracing::warn!(target: "rho_coding_agent::worktree::programs", path = %path.display(), %error, "could not tell where a project's git settings are; they don't count as trusted");
            return false;
        }
    };
    let Some((top, git_dir)) = answer.split_once('\n') else {
        return false;
    };
    let git = Path::new(top).join(".git");
    let folder = std::fs::symlink_metadata(&git).is_ok_and(|found| found.is_dir());
    // A linked worktree's names its repository in that file.
    let is_whole = !git.join("commondir").exists();
    let [git, git_dir] = [&git, Path::new(git_dir)].map(|path| super::canonical(path).ok());
    folder && is_whole && git.is_some() && git == git_dir
}

/// Whose programs one git command may start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Programs {
    /// The repository's own too: git runs as the person's does.
    Repositorys,
    /// Those of the person's own settings only.
    Persons,
}

use rho_git::checkout::{as_the_persons, no_fetch, off};
/// `git args` in `dir`, with none of the programs that only the repository's
/// own settings name.
pub(super) async fn command(
    dir: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Result<tokio::process::Command, WorktreeError> {
    let args: Vec<OsString> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_owned())
        .collect();
    let (globals, rest) = args.split_at(subcommand_at(&args));
    let mut command = as_the_persons(dir);
    off(&mut command);
    debug_assert!(
        rest.first().is_none_or(|name| name != "status"),
        "it reads files, those of submodules too: see `told::git_on`"
    );
    match rest.first() {
        Some(name) if READS.iter().any(|read| name == read) => {
            no_fetch(&mut command);
        }
        _ => Without::read(dir, globals).await?.apply(&mut command),
    }
    command.args(args);
    Ok(command)
}

/// Where in `args` git's own options end and its command is.
fn subcommand_at(args: &[OsString]) -> usize {
    let mut at = 0;
    while let Some(option) = args.get(at).and_then(|arg| arg.to_str()) {
        at += match option {
            "-c" | "--git-dir" | "--work-tree" => 2,
            option if option.starts_with("--") => 1,
            _ => break,
        };
    }
    at.min(args.len())
}

#[cfg(all(test, unix))]
#[path = "programs_tests.rs"]
mod tests;
