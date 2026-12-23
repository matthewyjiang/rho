//! Locate `agy` and build the `agy acp` command line.

use std::{ffi::OsString, path::Path};

use crate::{
    cli_runtime::CliExecutable,
    paths::without_verbatim_prefix,
    session_environment::{Ambient, PathOwner},
};

use super::agent_file::RunAgent;

pub(crate) const AGY_PROGRAM: &str = "agy";

/// agy settings directory Rho runs use, under agy's app data directory
/// (`~/.gemini/antigravity-cli/rho`). Sign-in lives one level up, so runs
/// stay signed in, but the user's own `settings.json` (which may set
/// `toolPermission: always-proceed`) is never read, so agy keeps asking Rho.
const RHO_CLI_DIR: &str = "rho";

/// agy's own terminal Google sign-in. It prints a link and accepts the
/// pasted code, so it also works over SSH.
pub(crate) const LOGIN_ARGS: &[&str] = &["acp", "--login"];

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AntigravityExecutableError {
    /// `agy` is not on the `PATH` `searched`.
    #[error("antigravity: {AGY_PROGRAM} not found on {searched}; install agy 1.5.0 or later")]
    BinaryMissing { searched: PathOwner },
}

/// Locate `agy` on the `PATH` of `environment`, the one it will run in.
pub(crate) fn resolve(environment: &Ambient) -> Result<CliExecutable, AntigravityExecutableError> {
    CliExecutable::resolve_in(AGY_PROGRAM, environment.path().as_deref()).ok_or(
        AntigravityExecutableError::BinaryMissing {
            searched: environment.path_owner(),
        },
    )
}

/// `agy acp` with Rho's settings directory; every run adds its agent.
pub(crate) const SERVER_ARGS: &[&str] = &["acp", "--cli_dir_name", RHO_CLI_DIR];

/// `agy acp` argv for one delegated run: [`SERVER_ARGS`], then the run's
/// log (see `agent_check`), agent workspace root and agent (see `agent_file`).
///
/// The run directory is canonical, so verbatim (`\\?\C:\…`) on Windows, and
/// agy 1.5.0 finds no agent under a root spelled so. It gets plain paths
/// where those name the same files.
pub(crate) fn server_args(agent: &RunAgent, log: &Path) -> Vec<OsString> {
    let mut argv: Vec<OsString> = SERVER_ARGS.iter().map(OsString::from).collect();
    argv.extend([
        "--log-file".into(),
        without_verbatim_prefix(log.to_path_buf()).into(),
        "--add-dir".into(),
        without_verbatim_prefix(agent.root.clone()).into(),
        "--agent".into(),
        agent.name.clone().into(),
    ]);
    argv
}

#[cfg(all(test, windows))]
#[path = "executable_tests.rs"]
mod tests;
