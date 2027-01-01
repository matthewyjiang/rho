//! What rho's own `git` commands share: how they run (`process`), how git
//! reads a folder without its helper programs (`reading`), how a git nobody
//! watches is kept from prompting (`prompts`), the reading of a
//! checkout's `.git` files without running git (`pointers`), and
//! whether a checkout's work is published (`published`).

use std::{path::Path, process::Stdio, time::Duration};

use rho_protocol::ClientEnvironment;

mod pointers;
mod process;
mod prompts;
pub mod published;
mod reading;
pub mod remote;
#[cfg(any(test, feature = "test-support"))]
pub mod test_git;

pub use pointers::{
    git_dir_at, git_may_find_repository, is_missing, may_be_in_repository, may_have, open_regular,
    read_small, same_device,
};
pub use process::{did_not_start, git_failure, output_within, NoOutput, Running, UNTRACKED_FILES};
pub use prompts::{
    forbid_prompt_env, forbid_prompts, SshCommand, SSH_COMMAND_CONFIG, SSH_COMMAND_ENV,
};
pub use reading::{entries, named, os_string, Contents, Reader, Whose};

/// Inherited variables that would point `git` at another repository than
/// the one a command names, as when rho runs inside a git hook. Commands
/// rho runs on a repository of its choosing remove them.
pub const LOCATION_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
];

/// How long one `git` command that reads local files may take
/// ([`output_within`]), such as a session's checkout
/// (`pull_requests::checkout`), what `rho/fs/files` asks before it streams,
/// what `rho/git/*` reads of a repository, or whether a Devin run's
/// workspace is pushed (`published`).
//
// `symbolic-ref` and `remote get-url origin` took 3 to 4 ms on 2026-11-23
// in rho's own worktree. `ls-files -z --deleted`, which stats every tracked
// file, took 10 ms there (3,447 files) and 60 to 70 ms in a made-up
// repository of 100,000 files on 2026-12-03, warm. `--no-optional-locks
// status --porcelain=v2 --branch --untracked-files=normal` took 20 ms in
// rho's worktree (3,840 files) and 40 ms in a made-up repository of
// 100,000 files on 2026-12-09, warm, and `for-each-ref --contains` over
// rho's 682 remote branches (2,071 commits) 20 to 40 ms. A tripwire for a
// hung filesystem; each caller says what it does past it.
pub const GIT_DEADLINE: Duration = Duration::from_secs(5);

/// `git`, to run in `dir` as a host call runs it, for a command that changes
/// something; one that reads goes through [`Reader`]: with only the client's
/// `environment`, so it is the git the user's shell finds, configured as
/// there, less [`LOCATION_ENV`]; never asking for a password, with no
/// input, and killed when dropped, as when the stream it feeds closes.
/// git is found on the client's `PATH` here, so the daemon starts it with
/// `posix_spawn` rather than forking itself
/// ([`rho_tools::process_session::program_on_path`]).
pub fn host_command(dir: &Path, environment: &ClientEnvironment) -> tokio::process::Command {
    let mut command = on_client_path("git", dir, environment);
    command.env_clear().envs(environment.iter());
    // After `env_clear`, which forgets the removals made before it.
    for name in LOCATION_ENV {
        command.env_remove(name);
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(dir)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

/// A command for `program` as a child with only `environment` finds it,
/// working in `dir`.
fn on_client_path(
    program: &str,
    dir: &Path,
    environment: &ClientEnvironment,
) -> tokio::process::Command {
    #[cfg(unix)]
    {
        let path = environment
            .iter()
            .filter(|(name, _)| *name == "PATH")
            .last()
            .map(|(_, value)| value);
        let found = rho_tools::process_session::program_on_path(
            program.as_ref(),
            path.map(std::ffi::OsStr::new),
            dir,
        );
        if let Some(found) = found {
            use std::os::unix::process::CommandExt;
            let mut command = tokio::process::Command::new(found);
            command.as_std_mut().arg0(program);
            return command;
        }
    }
    #[cfg(not(unix))]
    let _ = (dir, environment);
    tokio::process::Command::new(program)
}
