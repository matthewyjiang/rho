//! `git.worktree_command`: a program of the user's that makes a session's
//! worktree in place of `git worktree add`, for a workspace that some tool of
//! theirs sets up, such as one that spans several repositories.
//!
//! rho runs it as it runs a forge adapter: only the user's own
//! `config.toml` names it, never a repository's files and never the model;
//! it runs without a shell, from the user's home, with only the base
//! environment, for at most [`DEADLINE`]. It reads one request on stdin,
//! `{"workspace", "name", "path"}`, makes the folder at `path`, and prints
//! `{"path", "cwd", "repos"}`: the folder, the directory in it the session
//! works in, and each git worktree it made there.
//!
//! What it made is checked before a session works in it, and cleanup checks
//! it as it does any folder under the worktree directory: a folder that is
//! one git worktree is removed and added back as one `git worktree add`
//! made, and one that holds several repositories is never removed by rho.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rho_protocol::SessionWorktree;
use serde::{Deserialize, Serialize};

use super::{canonical, folder, opening, Added, Folder, Head, Started, WorktreeError};
use crate::{
    config::ForgeProgram,
    process_tree::{supervised_output_capped, CappedError, OutputCaps},
    session_environment::Ambient,
};

/// How long the command may take to make a worktree.
//
// Tripwire: a tool that clones or checks out several repositories can take
// minutes, and a session waits on it to open, so this only stops one that
// hangs.
const DEADLINE: Duration = Duration::from_secs(5 * 60);

/// The most bytes of its answer rho reads: a tripwire for a program that
/// prints without end. An answer lists paths, a few hundred bytes each.
const ANSWER_MAX_BYTES: usize = 1 << 20;

/// How much of the end of its stderr rho keeps, to say why it failed. Only
/// the last line is shown.
const STDERR_TAIL_BYTES: usize = 16 << 10;

/// The program and arguments `git.worktree_command` names.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "Vec<String>", into = "Vec<String>")]
pub(crate) struct WorktreeCommand {
    program: ForgeProgram,
    args: Vec<String>,
}

impl TryFrom<Vec<String>> for WorktreeCommand {
    type Error = String;

    fn try_from(command: Vec<String>) -> Result<Self, String> {
        let mut words = command.into_iter();
        let program = words
            .next()
            .ok_or("names no program; give it as the first of the list")?;
        let program = ForgeProgram::try_from(program).map_err(|_| {
            "its program is an absolute path, one from the home (\"~/bin/make-worktree\"), or a name on the PATH"
                .to_owned()
        })?;
        Ok(Self {
            program,
            args: words.collect(),
        })
    }
}

impl From<WorktreeCommand> for Vec<String> {
    fn from(command: WorktreeCommand) -> Self {
        std::iter::once(command.program.into())
            .chain(command.args)
            .collect()
    }
}

/// What the command reads on stdin.
#[derive(Serialize)]
struct Request<'a> {
    /// The canonical directory the session was asked to work in.
    workspace: &'a Path,
    /// A new name, unique to this worktree, for its folder and branches.
    name: &'a str,
    /// Where to make the folder: `name` under the worktree directory.
    path: &'a Path,
}

/// What the command prints.
#[derive(Deserialize)]
struct Answer {
    path: PathBuf,
    cwd: PathBuf,
    repos: Vec<PathBuf>,
}

/// Makes a worktree under `root` for a session asked to work in
/// `workspace`, a canonical directory, by running `command` with the
/// variables of `environment`.
pub(super) async fn add(
    root: &Path,
    workspace: &Path,
    command: &WorktreeCommand,
    environment: &Ambient,
) -> Result<Added, WorktreeError> {
    let name = super::new_name(workspace);
    std::fs::create_dir_all(root).map_err(|error| WorktreeError::Io {
        path: root.to_path_buf(),
        error,
    })?;
    let path = canonical(root)?.join(&name);
    let opening = opening(&path);
    let failed = |detail| WorktreeError::Command {
        path: path.clone(),
        detail,
    };
    let request = Request {
        workspace,
        name: &name,
        path: &path,
    };
    let answer = run(command, environment, &request).await.map_err(failed)?;
    let (cwd, branch) = check(&path, answer).await.map_err(failed)?;
    Ok(Added {
        worktree: SessionWorktree {
            branch,
            path,
            origin: workspace.to_path_buf(),
        },
        cwd,
        started: Started::Command,
        opening,
    })
}

/// Runs `command` once with `request` on its stdin, and reads its answer.
async fn run(
    command: &WorktreeCommand,
    environment: &Ambient,
    request: &Request<'_>,
) -> Result<Answer, String> {
    let home = crate::paths::home_dir_from_env(|name| environment.read_os(name))
        .filter(|home| home.is_absolute())
        .ok_or("the environment names no home folder (HOME)")?;
    let program = command
        .program
        .locate(&home, environment.path().as_deref())
        .ok_or_else(|| format!("there is no program {} that rho may run", command.program))?;
    let input = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    let mut process = tokio::process::Command::new(&program);
    // First: it clears the environment.
    environment.apply_base(&mut process, crate::child_env::rho_home().as_deref());
    process
        .args(&command.args)
        .current_dir(&home)
        .kill_on_drop(true);
    let caps = OutputCaps {
        stdout: ANSWER_MAX_BYTES,
        stderr_tail: STDERR_TAIL_BYTES,
    };
    let output = match tokio::time::timeout(
        DEADLINE,
        supervised_output_capped(&mut process, input, caps),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(CappedError::Io(error))) => {
            return Err(format!("could not run {}: {error}", program.display()))
        }
        Ok(Err(CappedError::TooLong)) => {
            return Err(format!(
                "it printed over {ANSWER_MAX_BYTES} bytes (ANSWER_MAX_BYTES), so rho stopped it"
            ))
        }
        Err(_) => {
            let secs = DEADLINE.as_secs();
            return Err(format!("it did not finish within {secs} seconds"));
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(
            match stderr.lines().map(str::trim).rfind(|line| !line.is_empty()) {
                Some(line) => line.to_owned(),
                None => match output.status.code() {
                    Some(code) => format!("it exited with status {code} and did not say why"),
                    None => "it was stopped by a signal".to_owned(),
                },
            },
        );
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("its answer is not {{\"path\", \"cwd\", \"repos\"}}: {error}"))
}

/// The session's directory and branch in what `answer` says was made at
/// `path`, once each part of it checks out: the folder asked for, a
/// directory in it, and git worktrees on a branch there. The branch is that
/// of the repository the directory is in, else of the first one listed.
async fn check(path: &Path, answer: Answer) -> Result<(PathBuf, String), String> {
    let placed = |named: &Path, what: &str| -> Result<PathBuf, String> {
        if !named.is_absolute() {
            return Err(format!("its {what} {} is not absolute", named.display()));
        }
        let at = canonical(named).map_err(|error| error.to_string())?;
        match at.starts_with(path) {
            true => Ok(at),
            false => Err(format!(
                "its {what} {} is outside the folder",
                named.display()
            )),
        }
    };
    if placed(&answer.path, "path")? != path {
        return Err(format!(
            "it made {}, not the folder it was given",
            answer.path.display()
        ));
    }
    let cwd = placed(&answer.cwd, "cwd")?;
    if !cwd.is_dir() {
        return Err(format!("its cwd {} is not a directory", cwd.display()));
    }
    let mut branches = Vec::with_capacity(answer.repos.len());
    for repo in &answer.repos {
        let at = placed(repo, "repository")?;
        let not = |why: &str| format!("its repository {} {why}", repo.display());
        match folder::identify(&at).await {
            Ok(Folder::Worktree(_, Head::Branch { name, .. })) => branches.push((at, name)),
            Ok(Folder::Worktree(_, Head::Detached { .. })) => return Err(not("is on no branch")),
            Ok(Folder::Leftover) | Err(_) => return Err(not("is not a git worktree")),
        }
    }
    // The deepest repository holding the directory, for nested ones.
    let holding = branches
        .iter()
        .filter(|(at, _)| cwd.starts_with(at))
        .max_by_key(|(at, _)| at.components().count());
    let (_, branch) = holding
        .or(branches.first())
        .ok_or("it listed no repository")?;
    Ok((cwd, branch.clone()))
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod tests;
