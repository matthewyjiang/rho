//! Devin CLI install and sign-in state, as `/doctor` and `/info` report it.
//!
//! The Devin CLI owns its sign-in (`devin auth login`), which
//! `devin acp --cloud` uses; Rho never stores or reads the token. Two
//! bounded probes read the state, neither of which starts a cloud session:
//! `devin --version`, and `devin auth status`, whose first line says who is
//! signed in. Rho reads that line alone: the rest names the account.

use std::time::Duration;

use thiserror::Error;

use crate::cli_runtime::{run_bounded_probe, CliExecutable, ProbeError};
use crate::session_environment::Ambient;

use super::executable::{self, DevinExecutableError, DEVIN_PROGRAM};

/// Same budget as the Claude and agy probes: cold starts and keychain
/// access can take seconds. `devin auth status` took 0.8 s (Devin CLI
/// 3000.16.16).
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DevinStatus {
    pub(crate) version: String,
    pub(crate) signed_in: bool,
}

#[derive(Debug, Error)]
pub(crate) enum DevinProbeError {
    #[error(transparent)]
    Missing(#[from] DevinExecutableError),
    #[error("devin: {0}")]
    Probe(#[from] ProbeError),
    /// Only the first line of the output: the rest may name the account.
    #[error("devin: `{DEVIN_PROGRAM} {command}` exited with {status}: {first_line}")]
    ExitStatus {
        command: &'static str,
        status: std::process::ExitStatus,
        first_line: String,
    },
    #[error("devin: `{DEVIN_PROGRAM} auth status` said neither signed in nor out: {first_line}")]
    UnknownAuthStatus { first_line: String },
}

impl DevinStatus {
    /// One-line summary for `/info` and `/doctor`.
    pub(crate) fn description(&self) -> String {
        if self.signed_in {
            format!("devin {} signed in", self.version)
        } else {
            "not signed in - run `devin auth login`".into()
        }
    }
}

/// What `devin auth status`'s first line says about sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthStatus {
    SignedIn,
    SignedOut,
    Unknown,
}

/// Devin CLI 3000.16.16 starts its status with "Logged in (via Devin)."
/// for a Devin account, the only kind `devin acp --cloud` takes; signed out
/// it says "Not logged in". Anything else, such as another kind of login,
/// is not evidence either way.
fn classify_auth_status(first_line: &str) -> AuthStatus {
    if first_line.starts_with("Logged in (via Devin)") {
        AuthStatus::SignedIn
    } else if first_line.starts_with("Not logged in") {
        AuthStatus::SignedOut
    } else {
        AuthStatus::Unknown
    }
}

/// The first nonblank line of `bytes`.
fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// Probe the `devin` on `PATH`.
pub(crate) async fn query() -> Result<DevinStatus, DevinProbeError> {
    let devin = executable::resolve(&Ambient::ThisProcess)?;
    let version = version(&devin).await?;
    let status = run_bounded_probe(&devin, &["auth", "status"], PROBE_TIMEOUT).await?;
    let line = match first_line(&status.stdout) {
        line if line.is_empty() => first_line(&status.stderr),
        line => line,
    };
    let signed_in = match classify_auth_status(&line) {
        AuthStatus::SignedIn => true,
        AuthStatus::SignedOut => false,
        AuthStatus::Unknown if !status.status.success() => {
            return Err(DevinProbeError::ExitStatus {
                command: "auth status",
                status: status.status,
                first_line: line,
            })
        }
        AuthStatus::Unknown => return Err(DevinProbeError::UnknownAuthStatus { first_line: line }),
    };
    Ok(DevinStatus { version, signed_in })
}

/// `devin --version`, as "3000.16.16 (37875ab7ce1e)": without the program
/// name it starts with.
async fn version(devin: &CliExecutable) -> Result<String, DevinProbeError> {
    let output = run_bounded_probe(devin, &["--version"], PROBE_TIMEOUT).await?;
    if !output.status.success() {
        return Err(DevinProbeError::ExitStatus {
            command: "--version",
            status: output.status,
            first_line: first_line(&output.stderr),
        });
    }
    let line = first_line(&output.stdout);
    Ok(line
        .strip_prefix(DEVIN_PROGRAM)
        .map_or(line.as_str(), str::trim_start)
        .to_owned())
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
