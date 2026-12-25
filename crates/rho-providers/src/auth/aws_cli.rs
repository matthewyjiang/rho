//! The AWS CLI, as Bedrock's AWS login needs it: the application runs it
//! ([`AwsCli`]), as it runs a custom host's credential command, and this
//! crate says what to run and reads the answer.
//!
//! Nothing here can repeat what the CLI printed as an error. A profile's
//! `credential_process` may print a secret there, so [`AwsCliOutput`] looks
//! at it once, for an expired SSO session, and drops it.

use std::{
    fmt,
    sync::{Arc, OnceLock, PoisonError, RwLock},
    time::Duration,
};

use futures_util::{future::BoxFuture, FutureExt as _};
use tokio::sync::mpsc;

/// One run of the AWS CLI.
#[derive(Clone)]
pub struct AwsCliRun {
    /// The arguments after `aws`.
    pub arguments: Vec<String>,
    /// The whole environment it runs with; `None` for this process's own.
    pub environment: Option<Vec<(String, String)>>,
    /// Past this, the CLI and everything it started are killed.
    pub deadline: Duration,
    /// Takes each line of standard output as it is printed, for a run that
    /// waits for a person after printing what to do.
    pub lines: Option<mpsc::UnboundedSender<String>>,
}

impl AwsCliRun {
    /// The subcommand and profile, for an error, such as
    /// `aws configure export-credentials --profile work`.
    fn shown(&self) -> String {
        let mut shown = String::from("aws");
        let subcommand = self
            .arguments
            .iter()
            .take_while(|argument| !argument.starts_with('-'));
        let profile = self
            .arguments
            .iter()
            .skip_while(|argument| *argument != "--profile");
        for argument in subcommand.chain(profile) {
            shown.push(' ');
            shown.push_str(argument);
        }
        shown
    }
}

/// How a run that ended by itself went. `Debug` hides what it printed.
#[derive(Clone, PartialEq, Eq)]
pub struct AwsCliOutput {
    /// The exit status; `None` when a signal ended it.
    status: Option<i32>,
    stdout: Vec<u8>,
    sso_session_expired: bool,
}

impl AwsCliOutput {
    /// `stderr` is only looked at for an expired SSO session, not kept.
    pub fn new(status: Option<i32>, stdout: Vec<u8>, stderr: &[u8]) -> Self {
        Self {
            status,
            stdout,
            sso_session_expired: sso_session_expired(&String::from_utf8_lossy(stderr)),
        }
    }
}

impl fmt::Debug for AwsCliOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AwsCliOutput")
            .field("status", &self.status)
            .field("stdout", &"[redacted]")
            .field("sso_session_expired", &self.sso_session_expired)
            .finish()
    }
}

/// Why a run gave no output, in rho's words.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AwsCliError {
    #[error(
        "the AWS CLI (`aws`) was not found on PATH; install AWS CLI v2 to sign Bedrock requests"
    )]
    NotFound,
    /// The operating system's reason.
    #[error("could not run the AWS CLI: {0}")]
    NotRun(String),
    #[error("it printed over {0} bytes")]
    TooLong(usize),
    #[error("it did not finish within {} seconds", .0.as_secs())]
    TimedOut(Duration),
    #[error("this program does not run the AWS CLI")]
    Unsupported,
}

/// Runs the AWS CLI.
///
/// Implementors run `aws` from the `PATH` of the run's environment, without
/// a shell, a terminal or input. The CLI and everything it started must be
/// killed at the deadline and when the future is dropped. No error may hold
/// anything the CLI printed: it is shown to the user.
pub trait AwsCli: Send + Sync {
    fn run(&self, run: AwsCliRun) -> BoxFuture<'static, Result<AwsCliOutput, AwsCliError>>;
}

/// The CLI of a program that never called [`register_aws_cli`].
struct Unsupported;

impl AwsCli for Unsupported {
    fn run(&self, _: AwsCliRun) -> BoxFuture<'static, Result<AwsCliOutput, AwsCliError>> {
        async { Err(AwsCliError::Unsupported) }.boxed()
    }
}

fn registry() -> &'static RwLock<Arc<dyn AwsCli>> {
    static CLI: OnceLock<RwLock<Arc<dyn AwsCli>>> = OnceLock::new();
    CLI.get_or_init(|| RwLock::new(Arc::new(Unsupported)))
}

/// Sets how this process runs the AWS CLI. Until then an AWS login fails;
/// a Bedrock API key needs no CLI.
pub fn register_aws_cli(cli: Arc<dyn AwsCli>) {
    *registry().write().unwrap_or_else(PoisonError::into_inner) = cli;
}

/// What [`register_aws_cli`] set.
pub(crate) fn aws_cli() -> Arc<dyn AwsCli> {
    Arc::clone(&registry().read().unwrap_or_else(PoisonError::into_inner))
}

/// Why a run did not do what it was for, in rho's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AwsCliFailure {
    pub(crate) message: String,
    pub(crate) kind: AwsCliFailureKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AwsCliFailureKind {
    /// The CLI could not be run, so no sign-in would help.
    NotRun,
    /// Signing in to IAM Identity Center again would fix it.
    SsoSessionExpired,
    Failed,
}

/// Runs `run` on `cli` and hands back its standard output, once it exited
/// successfully.
pub(crate) async fn run_to_success(
    cli: &dyn AwsCli,
    run: AwsCliRun,
) -> Result<Vec<u8>, AwsCliFailure> {
    let shown = run.shown();
    let output = cli.run(run).await.map_err(|error| match error {
        AwsCliError::NotFound | AwsCliError::NotRun(_) | AwsCliError::Unsupported => {
            AwsCliFailure {
                message: error.to_string(),
                kind: AwsCliFailureKind::NotRun,
            }
        }
        AwsCliError::TooLong(_) | AwsCliError::TimedOut(_) => AwsCliFailure {
            message: format!("`{shown}` failed: {error}"),
            kind: AwsCliFailureKind::Failed,
        },
    })?;
    let ended = match output.status {
        Some(0) => return Ok(output.stdout),
        Some(status) => format!("exited with status {status}"),
        None => "was stopped by a signal".to_owned(),
    };
    let (reason, kind) = if output.sso_session_expired {
        (
            ": the profile's SSO session expired",
            AwsCliFailureKind::SsoSessionExpired,
        )
    } else {
        ("", AwsCliFailureKind::Failed)
    };
    Err(AwsCliFailure {
        message: format!("`{shown}` {ended}{reason}"),
        kind,
    })
}

/// Whether the CLI refused an export because the profile's IAM Identity
/// Center session expired or was never started, which `aws sso login`
/// fixes. The CLI says so in a few ways, all naming SSO: "The SSO session
/// associated with this profile has expired or is otherwise invalid",
/// "Error when retrieving token from sso: Token has expired and refresh
/// failed", "Error loading SSO Token: Token for … does not exist".
fn sso_session_expired(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    stderr.contains("sso")
        && ["expired", "aws sso login", "does not exist", "invalid"]
            .iter()
            .any(|sign| stderr.contains(sign))
}

/// A stand-in CLI for tests: `answer` ends each run.
#[cfg(test)]
pub(crate) struct ScriptedCli<F>(pub(crate) F);

#[cfg(test)]
impl<F> AwsCli for ScriptedCli<F>
where
    F: Fn(&AwsCliRun) -> Result<AwsCliOutput, AwsCliError> + Send + Sync,
{
    fn run(&self, run: AwsCliRun) -> BoxFuture<'static, Result<AwsCliOutput, AwsCliError>> {
        let answer = (self.0)(&run);
        async move { answer }.boxed()
    }
}

#[cfg(test)]
#[path = "aws_cli_tests.rs"]
mod tests;
