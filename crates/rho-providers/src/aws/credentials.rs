//! AWS credentials from the AWS CLI.
//!
//! Rho does not resolve AWS credentials itself. It runs
//! `aws configure export-credentials --format process`, which prints the
//! credentials the CLI would use for the selected profile from whatever
//! source the profile names: IAM Identity Center, a role to assume, static
//! keys, `credential_process`, or container or instance credentials. The
//! command runs without a shell, with the caller's whole environment, in a
//! process group of its own that is stopped with it, and its output is
//! cached until shortly before the credentials expire, or until Bedrock
//! refuses them.

use std::{
    ffi::OsString,
    fmt,
    time::{Duration, SystemTime},
};

use serde::Deserialize;
use tokio::sync::Mutex;

use super::AwsEnvironment;
use crate::model::ModelError;

/// Credentials this close to expiry are exported again before use.
const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);
/// How long the CLI may take, which covers a role it assumes or a
/// `credential_process` it runs.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(60);
/// The most characters of the CLI's error output an error repeats.
const STDERR_LIMIT: usize = 400;

/// One set of AWS credentials. `Debug` shows only the access key id.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AwsCredentials {
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
    expires_at: Option<SystemTime>,
}

impl AwsCredentials {
    pub(crate) fn new(
        access_key_id: impl Into<String>,
        secret_access_key: impl Into<String>,
        session_token: Option<String>,
        expires_at: Option<SystemTime>,
    ) -> Self {
        Self {
            access_key_id: access_key_id.into(),
            secret_access_key: secret_access_key.into(),
            session_token: session_token.filter(|token| !token.is_empty()),
            expires_at,
        }
    }

    pub(crate) fn access_key_id(&self) -> &str {
        &self.access_key_id
    }

    pub(crate) fn secret_access_key(&self) -> &str {
        &self.secret_access_key
    }

    pub(crate) fn session_token(&self) -> Option<&str> {
        self.session_token.as_deref()
    }

    fn usable_at(&self, now: SystemTime) -> bool {
        self.expires_at
            .is_none_or(|expires_at| now + REFRESH_MARGIN < expires_at)
    }
}

impl fmt::Debug for AwsCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AwsCredentials")
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// The `credential_process` JSON (version 1) that
/// `aws configure export-credentials --format process` prints.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProcessOutput {
    version: u32,
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
    expiration: Option<String>,
}

fn credential_error(message: impl Into<String>) -> ModelError {
    ModelError::SignIn(message.into())
}

pub(crate) fn parse_process_output(stdout: &[u8]) -> Result<AwsCredentials, ModelError> {
    let output: ProcessOutput = serde_json::from_slice(stdout)
        .map_err(|_| credential_error("the AWS CLI did not print version 1 credentials JSON"))?;
    if output.version != 1 {
        return Err(credential_error(format!(
            "the AWS CLI printed credentials version {}; only version 1 is supported",
            output.version
        )));
    }
    let expires_at = output
        .expiration
        .as_deref()
        .map(|value| {
            chrono::DateTime::parse_from_rfc3339(value)
                .map(SystemTime::from)
                .map_err(|_| credential_error("the AWS CLI printed an unreadable Expiration"))
        })
        .transpose()?;
    Ok(AwsCredentials::new(
        output.access_key_id,
        output.secret_access_key,
        output.session_token,
        expires_at,
    ))
}

/// The CLI arguments that export `profile`'s credentials, or those of the
/// profile the environment selects.
pub(crate) fn export_arguments(profile: Option<&str>) -> Vec<&str> {
    let mut arguments = vec!["configure", "export-credentials", "--format", "process"];
    if let Some(profile) = profile {
        arguments.extend(["--profile", profile]);
    }
    arguments
}

/// The error for an export that exited unsuccessfully, with what the CLI
/// printed and how to sign in again.
pub(super) fn export_failure(profile: Option<&str>, stderr: &[u8]) -> ModelError {
    let detail = stderr_detail(stderr);
    let flag = profile.map_or_else(String::new, |profile| format!(" --profile {profile}"));
    let detail = if detail.is_empty() {
        String::new()
    } else {
        format!(": {detail}")
    };
    credential_error(format!(
        "`aws configure export-credentials{flag}` failed{detail}. Run /login aws-bedrock to sign in again"
    ))
}

/// Where credentials are exported from.
enum Export {
    /// The AWS CLI, run as `program`.
    Cli { program: OsString },
    /// Canned credentials, one per export, for tests.
    #[cfg(test)]
    Canned(std::sync::Mutex<std::collections::VecDeque<AwsCredentials>>),
}

/// Exports and caches the AWS credentials of one environment and profile.
pub(crate) struct AwsCliCredentials {
    env: AwsEnvironment,
    /// The profile `--profile` names. `None` leaves the choice to the CLI,
    /// which reads `AWS_PROFILE`.
    profile: Option<String>,
    export: Export,
    cached: Mutex<Option<AwsCredentials>>,
}

impl AwsCliCredentials {
    pub(crate) fn new(env: AwsEnvironment, profile: Option<String>) -> Self {
        Self::with_export(
            env,
            profile,
            Export::Cli {
                program: "aws".into(),
            },
        )
    }

    fn with_export(env: AwsEnvironment, profile: Option<String>, export: Export) -> Self {
        Self {
            env,
            profile,
            export,
            cached: Mutex::new(None),
        }
    }

    /// A source that runs `program` instead of `aws`.
    #[cfg(test)]
    pub(crate) fn with_program(profile: Option<&str>, program: &str) -> Self {
        Self::with_export(
            AwsEnvironment::default(),
            profile.map(str::to_owned),
            Export::Cli {
                program: program.into(),
            },
        )
    }

    /// A source that hands out `credentials` in order, one per export.
    #[cfg(test)]
    pub(crate) fn canned(credentials: Vec<AwsCredentials>) -> Self {
        Self::with_export(
            AwsEnvironment::default(),
            None,
            Export::Canned(std::sync::Mutex::new(credentials.into())),
        )
    }

    /// Cached credentials while they stay usable, else a fresh export.
    pub(crate) async fn credentials(&self) -> Result<AwsCredentials, ModelError> {
        let mut cached = self.cached.lock().await;
        if let Some(credentials) = cached
            .as_ref()
            .filter(|credentials| credentials.usable_at(SystemTime::now()))
        {
            return Ok(credentials.clone());
        }
        let credentials = self.export().await?;
        *cached = Some(credentials.clone());
        Ok(credentials)
    }

    /// Forgets the cached credentials, which Bedrock refused, so the next
    /// request exports again.
    pub(crate) async fn forget(&self) {
        *self.cached.lock().await = None;
    }

    async fn export(&self) -> Result<AwsCredentials, ModelError> {
        let program = match &self.export {
            Export::Cli { program } => program,
            #[cfg(test)]
            Export::Canned(queue) => {
                return queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .ok_or_else(|| credential_error("no canned credentials left"));
            }
        };
        let output = run_cli(
            program,
            &self.env,
            &export_arguments(self.profile.as_deref()),
            EXPORT_TIMEOUT,
        )
        .await?;
        if !output.status.success() {
            return Err(export_failure(self.profile.as_deref(), &output.stderr));
        }
        parse_process_output(&output.stdout)
    }
}

/// A command for the AWS CLI at `program`, without a shell, stdin closed,
/// with `env`'s whole environment when it has one (a daemon client's), else
/// this process's. It runs in a process group of its own, which
/// [`ProcessGroup`] stops.
pub(crate) fn cli_command(
    program: &std::ffi::OsStr,
    env: &AwsEnvironment,
    arguments: &[&str],
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    command.args(arguments);
    if let Some(full) = env.full() {
        command
            .env_clear()
            .envs(full.iter().map(|(name, value)| (name, value)));
    }
    #[cfg(unix)]
    command.process_group(0);
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    command
}

/// The process group of an AWS CLI run, which [`cli_command`] gives each:
/// dropped before the CLI is waited for to its end (a cancel, a client that
/// left, a timeout), it kills the whole group, so what the CLI started (a
/// `credential_process`, a browser helper) stops with it. On Windows only
/// the CLI itself is killed.
pub(crate) struct ProcessGroup {
    #[cfg_attr(not(unix), allow(dead_code))]
    leader: Option<u32>,
}

impl ProcessGroup {
    pub(crate) fn of(child: &tokio::process::Child) -> Self {
        Self { leader: child.id() }
    }

    /// The CLI ended on its own: leave the group be.
    pub(crate) fn ended(mut self) {
        self.leader = None;
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(leader) = self.leader.and_then(|pid| i32::try_from(pid).ok()) {
            // SAFETY: killpg takes no pointers. The group is the CLI's own,
            // made by `process_group(0)`, and its leader was not reaped yet.
            unsafe { libc::killpg(leader, libc::SIGKILL) };
        }
    }
}

/// Runs the AWS CLI at `program` with `arguments` (see [`cli_command`])
/// to its end, within `timeout`, after which its whole process group is
/// killed. A missing CLI and a timeout are credentials errors that say so;
/// the exit status is the caller's to read.
pub(crate) async fn run_cli(
    program: &std::ffi::OsStr,
    env: &AwsEnvironment,
    arguments: &[&str],
    timeout: Duration,
) -> Result<std::process::Output, ModelError> {
    let shown = arguments
        .iter()
        .take_while(|argument| !argument.starts_with('-'))
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let child = cli_command(program, env, arguments)
        .spawn()
        .map_err(spawn_error)?;
    let group = ProcessGroup::of(&child);
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| {
            credential_error(format!(
                "`aws {shown}` did not finish within {} seconds",
                timeout.as_secs()
            ))
        })?
        .map_err(|error| credential_error(format!("could not run the AWS CLI: {error}")))?;
    group.ended();
    Ok(output)
}

/// Why the AWS CLI could not be started.
pub(crate) fn spawn_error(error: std::io::Error) -> ModelError {
    match error.kind() {
        std::io::ErrorKind::NotFound => credential_error(
            "the AWS CLI (`aws`) was not found on PATH; install AWS CLI v2 to sign Bedrock requests",
        ),
        _ => credential_error(format!("could not run the AWS CLI: {error}")),
    }
}

/// What the CLI printed on stderr, on one line and at most
/// [`STDERR_LIMIT`] characters, without a final period.
pub(crate) fn stderr_detail(stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let mut detail = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((cut, _)) = detail.char_indices().nth(STDERR_LIMIT) {
        detail.truncate(cut);
        detail.push('…');
    }
    detail.trim_end_matches('.').to_owned()
}

#[cfg(test)]
#[path = "credentials_tests.rs"]
mod tests;
