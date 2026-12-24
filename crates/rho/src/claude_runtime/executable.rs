//! Locate `claude-agent-acp`, the ACP adapter Rho runs Claude Code through.
//!
//! The adapter bundles the Claude CLI it drives and runs that CLI with the
//! arguments after [`CLI`]. Sign-in, auth status, the version probe, and the
//! `/usage` panel all go through it, so one install serves every Claude
//! surface and the CLI always matches the adapter's Agent SDK. Resolution and
//! invocation rules are generic and live in [`crate::cli_runtime`].
//!
//! The adapter on the `PATH` wins; without one there, Rho runs its own copy,
//! which [`super::install`] puts in the rho home ([`own_copy`]). Every lookup
//! of the adapter goes through here, or as a workflow's does, which looks up
//! any program by name, takes [`own_copy`] last, so none misses that copy.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use crate::{cli_runtime::CliExecutable, session_environment::Ambient};

use super::auth::ClaudeAuthError;

/// Program name resolved on the `PATH` of the environment it runs in.
pub(crate) const ADAPTER_PROGRAM: &str = "claude-agent-acp";

/// The npm package that carries [`ADAPTER_PROGRAM`].
pub(super) const PACKAGE: &str = "@agentclientprotocol/claude-agent-acp";

/// `claude-agent-acp --cli <args>` runs the bundled Claude CLI with `<args>`.
pub(crate) const CLI: &str = "--cli";

/// What a person runs to install the adapter on their own `PATH`.
pub(crate) const INSTALL_COMMAND: &str = "npm install -g @agentclientprotocol/claude-agent-acp";

/// Why no adapter can run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Missing {
    /// It is neither on the `PATH` nor in the rho home.
    Adapter,
    /// Only Rho's own copy is there, a Node.js script, and the `PATH` it
    /// would run with has no `node`.
    Node,
}

/// Locate the adapter that runs in `environment`: the one on its `PATH`,
/// else Rho's own copy. On Windows, prefer real binaries and then `.cmd` /
/// `.ps1` shims that Rust's bare-name lookup will not find.
pub(crate) fn resolve(environment: &Ambient) -> Result<CliExecutable, ClaudeAuthError> {
    let searched = environment.path_owner();
    resolve_on(environment.path().as_deref()).map_err(|missing| match missing {
        Missing::Adapter => ClaudeAuthError::BinaryMissing { searched },
        Missing::Node => ClaudeAuthError::NodeMissing { searched },
    })
}

/// [`resolve`], for a child that runs with `path` as its `PATH`.
pub(crate) fn resolve_on(path: Option<&OsStr>) -> Result<CliExecutable, Missing> {
    resolve_in(path, own_copy().as_deref())
}

/// [`resolve_on`], with Rho's own copy, if installed, at `own_copy`.
pub(crate) fn resolve_in(
    path: Option<&OsStr>,
    own_copy: Option<&Path>,
) -> Result<CliExecutable, Missing> {
    if let Some(found) = CliExecutable::resolve_in(ADAPTER_PROGRAM, path) {
        return Ok(found);
    }
    let own_copy = own_copy
        .filter(|program| crate::executable::is_executable_file(program))
        .ok_or(Missing::Adapter)?;
    CliExecutable::resolve_in("node", path).ok_or(Missing::Node)?;
    Ok(CliExecutable::from_path(own_copy))
}

/// Where this process's rho home keeps Rho's own copy of the adapter,
/// whether or not it is installed.
pub(crate) fn own_copy() -> Option<PathBuf> {
    // Absolute, as the adapter runs in a session's directory.
    let rho_home = std::path::absolute(crate::paths::rho_dir().ok()?).ok()?;
    Some(program_in(&crate::paths::claude_adapter_dir(&rho_home)))
}

/// Where `npm install -g --prefix <prefix>` puts the adapter's program: npm
/// links it in `bin`, and on Windows writes a `.cmd` shim in `prefix` itself.
pub(super) fn program_in(prefix: &Path) -> PathBuf {
    if cfg!(windows) {
        prefix.join(format!("{ADAPTER_PROGRAM}.cmd"))
    } else {
        prefix.join("bin").join(ADAPTER_PROGRAM)
    }
}

#[cfg(test)]
#[path = "executable_tests.rs"]
mod tests;
