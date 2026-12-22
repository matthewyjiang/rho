//! Locate `kiro-cli` and build the `kiro-cli acp` command line.

use std::ffi::OsString;

use crate::{
    cli_runtime::CliExecutable,
    session_environment::{Ambient, PathOwner},
};

use super::fence::WorkspaceTrust;

pub(crate) const KIRO_PROGRAM: &str = "kiro-cli";

/// Kiro's ACP server on its V3 agent, whose permission rules rho's fence is
/// written in, signed in as `kiro-cli` is: `--auth-method cli` has it answer
/// the agent's token requests, whichever kind of sign-in it holds.
pub(crate) const SERVER_ARGS: &[&str] = &["acp", "--agent-engine", "v3", "--auth-method", "cli"];

/// Starts Kiro with the workspace untrusted (kiro-cli 3.9.0 and later),
/// where it runs no hooks. Written with `=`: with a space, Kiro's agent
/// hangs at startup.
pub(crate) const UNTRUSTED_WORKSPACE: &str = "--workspace-trust=untrusted";

/// The run's environment on top of its session's: Kiro's own classifier
/// approves nothing for the person, and Kiro spends no credits on a session
/// title nobody sees.
const ENVIRONMENT: [(&str, &str); 2] = [
    ("KIRO_TRUST_CLASSIFIER_MODE", "off"),
    ("KIRO_DISABLE_SESSION_TITLE_LLM", "true"),
];

/// `kiro-cli`'s arguments for a run in a workspace Kiro treats as `trust`.
pub(crate) fn server_args(trust: WorkspaceTrust) -> Vec<OsString> {
    let flag = match trust {
        WorkspaceTrust::Untrusted => Some(UNTRUSTED_WORKSPACE),
        WorkspaceTrust::KiroDefault => None,
    };
    SERVER_ARGS
        .iter()
        .copied()
        .chain(flag)
        .map(OsString::from)
        .collect()
}

/// [`ENVIRONMENT`], as a spawn plan takes it.
pub(crate) fn environment() -> Vec<(OsString, OsString)> {
    ENVIRONMENT
        .into_iter()
        .map(|(name, value)| (name.into(), value.into()))
        .collect()
}

/// What to do about a `kiro-cli` whose run failed, when `log`, what it wrote
/// to stderr, says it takes no [`UNTRUSTED_WORKSPACE`]. Running it
/// without would let the person's hooks approve calls.
pub(super) fn explain_exit(log: &str) -> Option<String> {
    let (flag, _) = UNTRUSTED_WORKSPACE.split_once('=')?;
    let refused = log
        .lines()
        .any(|line| line.contains("unexpected argument") && line.contains(flag));
    refused.then(|| {
        format!("kiro: this {KIRO_PROGRAM} is too old to run in Plan or Supervised (it takes no `{flag}`): update Kiro CLI to 3.9.0 or later, then try again")
    })
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum KiroExecutableError {
    /// `kiro-cli` is not on the `PATH` `searched`.
    #[error("kiro: {KIRO_PROGRAM} not found on {searched}; install Kiro CLI from https://kiro.dev/docs/cli/")]
    BinaryMissing { searched: PathOwner },
}

/// Locate `kiro-cli` on the `PATH` of `environment`, the one it will run in.
pub(crate) fn resolve(environment: &Ambient) -> Result<CliExecutable, KiroExecutableError> {
    CliExecutable::resolve_in(KIRO_PROGRAM, environment.path().as_deref()).ok_or(
        KiroExecutableError::BinaryMissing {
            searched: environment.path_owner(),
        },
    )
}
