//! Locate `devin` and build the `devin acp --cloud` command line.

use crate::{
    cli_runtime::CliExecutable,
    session_environment::{Ambient, PathOwner},
};

pub(crate) const DEVIN_PROGRAM: &str = "devin";

/// The Devin CLI's ACP server for Devin Cloud: a relay to a cloud session,
/// which speaks ACP v2 and supports `session/resume`. Plain `devin acp`
/// runs a local agent on v1 with no `session/resume`, which a session's
/// later turns need.
pub(crate) const SERVER_ARGS: &[&str] = &["acp", "--cloud"];

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DevinExecutableError {
    /// `devin` is not on the `PATH` `searched`.
    #[error("devin: {DEVIN_PROGRAM} not found on {searched}; install the Devin CLI")]
    BinaryMissing { searched: PathOwner },
}

/// Locate `devin` on the `PATH` of `environment`, the one it will run in.
pub(crate) fn resolve(environment: &Ambient) -> Result<CliExecutable, DevinExecutableError> {
    CliExecutable::resolve_in(DEVIN_PROGRAM, environment.path().as_deref()).ok_or(
        DevinExecutableError::BinaryMissing {
            searched: environment.path_owner(),
        },
    )
}
