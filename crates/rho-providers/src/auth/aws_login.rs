//! The AWS login of `aws-bedrock` (`aws-login`): check that the AWS CLI
//! exports credentials for a profile, and sign in to IAM Identity Center
//! with `aws sso login` when the profile's session expired.
//!
//! Rho still resolves no AWS credentials itself. Every step runs the AWS
//! CLI without a shell, with the whole environment of whoever signs in, in
//! a process group that is stopped with the login, and nothing it prints is
//! kept: the login records only the profile and region (in config), and
//! requests export credentials again as they always do.
//!
//! [`AwsLogin::start`] exports once. When that works the login is done and
//! shows no prompt. When it fails because the SSO session expired
//! ([`sso_session_expired`]), it starts `aws sso login --no-browser` and
//! returns once the CLI printed the page to open and any device code
//! ([`SsoPromptParser`]), with what is left: waiting for the person, then
//! one more export.

use std::{ffi::OsString, future::Future, pin::Pin, time::Duration};

use tokio::io::{AsyncBufReadExt, AsyncReadExt};

use super::{login_dispatch::InteractiveLoginMode, login_prompt::LoginPrompt};
use crate::{
    aws::{
        self,
        credentials::{
            cli_command, export_arguments, parse_process_output, run_cli, spawn_error,
            stderr_detail, ProcessGroup,
        },
        AwsEnvironment,
    },
    credentials::CredentialStore,
    model::ModelError,
};

/// How long the CLI may take to read a setting or export.
const CLI_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a person has to finish `aws sso login`. IAM Identity Center's
/// device codes last ten minutes.
const SSO_LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How long `aws sso login` may stay quiet after printing a URL before the
/// prompt is shown without the rest (a code, or a URL with the code).
const PROMPT_SETTLE: Duration = Duration::from_millis(1500);

/// Why an AWS login failed, in words for a person. Never holds a secret:
/// the export's stdout is parsed and dropped, and only stderr is quoted.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct AwsLoginError(String);

impl AwsLoginError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl From<ModelError> for AwsLoginError {
    fn from(error: ModelError) -> Self {
        match error {
            ModelError::SignIn(message) | ModelError::Credentials(message) => Self(message),
            error => Self(error.to_string()),
        }
    }
}

/// What is left of a login once its prompt is out: the person signs in,
/// then the credentials are exported again. Dropping it stops the CLI.
pub type SsoSignIn = Pin<Box<dyn Future<Output = Result<(), AwsLoginError>> + Send>>;

/// How [`AwsLogin::start`] went.
pub enum AwsLoginStart {
    /// The CLI exports credentials for the profile: signed in, no prompt.
    SignedIn,
    /// The SSO session expired, and `aws sso login` waits for the person.
    SsoLogin {
        prompt: LoginPrompt,
        finish: SsoSignIn,
    },
}

/// The AWS CLI as whoever signs in runs it.
#[derive(Clone)]
pub struct AwsLogin {
    env: AwsEnvironment,
    program: OsString,
}

impl AwsLogin {
    /// The CLI with the environment of whoever `store` belongs to: the
    /// signing-in client's, for a daemon.
    pub fn for_store(store: &dyn CredentialStore) -> Self {
        Self::with_program(AwsEnvironment::of_store(store), "aws")
    }

    fn with_program(env: AwsEnvironment, program: impl Into<OsString>) -> Self {
        Self {
            env,
            program: program.into(),
        }
    }

    /// The region a login to `profile` uses when config names none:
    /// `AWS_REGION`, then `AWS_DEFAULT_REGION`, then the profile's `region`
    /// (`aws configure get region`). `None` when none is set or valid.
    pub async fn default_region(&self, profile: Option<&str>) -> Option<String> {
        let from_env = ["AWS_REGION", "AWS_DEFAULT_REGION"]
            .into_iter()
            .find_map(|name| self.env.get(name))
            .map(str::to_owned);
        let region = match from_env {
            Some(region) => region,
            None => {
                let mut arguments = vec!["configure", "get", "region"];
                if let Some(profile) = profile {
                    validate_profile(profile).ok()?;
                    arguments.extend(["--profile", profile]);
                }
                let output = run_cli(&self.program, &self.env, &arguments, CLI_TIMEOUT)
                    .await
                    .ok()?;
                // It exits 1 when the profile sets no region.
                if !output.status.success() {
                    return None;
                }
                String::from_utf8_lossy(&output.stdout).trim().to_owned()
            }
        };
        aws::validate_region(&region).ok().map(|()| region)
    }

    /// Whether the CLI exports credentials for `profile` now: `false` once
    /// its SSO session expired, so the login shows signed out and is
    /// offered again. Nothing exported is kept.
    pub async fn signed_in(&self, profile: Option<&str>) -> bool {
        profile.is_none_or(|profile| validate_profile(profile).is_ok())
            && self.export(profile).await.is_ok()
    }

    /// Starts a login to `profile` (the one the environment selects when
    /// `None`); see the module docs. `mode` picks the flow of
    /// `aws sso login`: the device code, or the browser redirect to the
    /// CLI's listener on this machine.
    pub async fn start(
        &self,
        profile: Option<&str>,
        mode: InteractiveLoginMode,
    ) -> Result<AwsLoginStart, AwsLoginError> {
        if let Some(profile) = profile {
            validate_profile(profile)?;
        }
        let stderr = match self.export(profile).await {
            Ok(()) => return Ok(AwsLoginStart::SignedIn),
            Err(ExportFailure::Unrunnable(message)) => return Err(AwsLoginError(message)),
            Err(ExportFailure::Refused(stderr)) => stderr,
        };
        if !sso_session_expired(&stderr) {
            return Err(refused_export(profile, &stderr));
        }
        let (prompt, signed_in) = self.sso_login(profile, mode).await?;
        let cli = self.clone();
        let profile = profile.map(str::to_owned);
        let finish = Box::pin(async move {
            signed_in.await?;
            match cli.export(profile.as_deref()).await {
                Ok(()) => Ok(()),
                Err(ExportFailure::Unrunnable(message)) => Err(AwsLoginError(message)),
                Err(ExportFailure::Refused(stderr)) => Err(AwsLoginError::new(format!(
                    "the SSO login finished, but {}",
                    refused_export(profile.as_deref(), &stderr)
                ))),
            }
        });
        Ok(AwsLoginStart::SsoLogin { prompt, finish })
    }

    /// Whether the CLI exports credentials for `profile`, which are parsed
    /// to be sure and then dropped; else what it printed on stderr.
    async fn export(&self, profile: Option<&str>) -> Result<(), ExportFailure> {
        let output = run_cli(
            &self.program,
            &self.env,
            &export_arguments(profile),
            CLI_TIMEOUT,
        )
        .await
        .map_err(|error| ExportFailure::Unrunnable(AwsLoginError::from(error).0))?;
        if !output.status.success() {
            return Err(ExportFailure::Refused(stderr_detail(&output.stderr)));
        }
        parse_process_output(&output.stdout)
            .map(drop)
            .map_err(|error| ExportFailure::Unrunnable(AwsLoginError::from(error).0))
    }

    /// Starts `aws sso login --no-browser` for `profile` and reads its
    /// output until it printed a prompt. Returns the prompt and the wait for
    /// the CLI to end, which stops its whole process group when dropped.
    async fn sso_login(
        &self,
        profile: Option<&str>,
        mode: InteractiveLoginMode,
    ) -> Result<(LoginPrompt, SsoSignIn), AwsLoginError> {
        let arguments = sso_login_arguments(profile, mode);
        let mut child = cli_command(&self.program, &self.env, &arguments)
            .spawn()
            .map_err(|error| AwsLoginError::from(spawn_error(error)))?;
        let group = ProcessGroup::of(&child);
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut stderr = child.stderr.take().expect("stderr is piped");
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        let mut parser = SsoPromptParser::default();
        let prompt = loop {
            let line = if parser.pending() {
                match tokio::time::timeout(PROMPT_SETTLE, lines.next_line()).await {
                    Ok(line) => line,
                    // Quiet after a URL: show what was printed so far.
                    Err(_) => break parser.settle(),
                }
            } else {
                lines.next_line().await
            };
            match line {
                Ok(Some(line)) => {
                    if let Some(prompt) = parser.feed(&line) {
                        break Some(prompt);
                    }
                }
                Ok(None) | Err(_) => break parser.settle(),
            }
        };
        let Some(prompt) = prompt else {
            // It printed no page to open: it ended, or failed at once.
            let mut buffer = Vec::new();
            let _ = stderr.read_to_end(&mut buffer).await;
            let _ = child.wait().await;
            group.ended();
            return Err(failed("aws sso login", &buffer));
        };
        let finish = Box::pin(async move {
            // Keep reading, so the CLI never blocks on a full pipe.
            let drain = async { while let Ok(Some(_)) = lines.next_line().await {} };
            let read_stderr = async {
                let mut buffer = Vec::new();
                let _ = stderr.read_to_end(&mut buffer).await;
                buffer
            };
            let waited = tokio::time::timeout(SSO_LOGIN_TIMEOUT, async {
                let ((), stderr, status) = tokio::join!(drain, read_stderr, child.wait());
                (stderr, status)
            })
            .await;
            let (stderr, status) = waited.map_err(|_| {
                AwsLoginError::new(format!(
                    "`aws sso login` did not finish within {} minutes",
                    SSO_LOGIN_TIMEOUT.as_secs() / 60
                ))
            })?;
            group.ended();
            match status {
                Ok(status) if status.success() => Ok(()),
                Ok(_) => Err(failed("aws sso login", &stderr)),
                Err(error) => Err(AwsLoginError::new(format!(
                    "could not wait for `aws sso login`: {error}"
                ))),
            }
        });
        Ok((prompt, finish))
    }
}

/// The arguments of `aws sso login` for `profile` in `mode`. The CLI never
/// opens a browser: whoever shows the prompt does.
pub(crate) fn sso_login_arguments(profile: Option<&str>, mode: InteractiveLoginMode) -> Vec<&str> {
    let mut arguments = vec!["sso", "login", "--no-browser"];
    if mode == InteractiveLoginMode::Device {
        arguments.push("--use-device-code");
    }
    if let Some(profile) = profile {
        arguments.extend(["--profile", profile]);
    }
    arguments
}

/// A profile name becomes a CLI argument, so one that looks like a flag
/// would change the command.
pub fn validate_profile(profile: &str) -> Result<(), AwsLoginError> {
    if profile.trim().is_empty() || profile.starts_with('-') || profile.trim() != profile {
        return Err(AwsLoginError::new(format!(
            "'{profile}' is not the name of an AWS CLI profile"
        )));
    }
    Ok(())
}

/// A region is used in a host name; see [`aws::validate_region`].
pub fn validate_region(region: &str) -> Result<(), AwsLoginError> {
    aws::validate_region(region).map_err(AwsLoginError::from)
}

fn failed(command: &str, stderr: &[u8]) -> AwsLoginError {
    let detail = stderr_detail(stderr);
    if detail.is_empty() {
        AwsLoginError::new(format!("`{command}` failed"))
    } else {
        AwsLoginError::new(format!("`{command}` failed: {detail}"))
    }
}

/// An export the CLI refused for a reason a sign-in would not fix.
fn refused_export(profile: Option<&str>, stderr: &str) -> AwsLoginError {
    let flag = profile.map_or_else(String::new, |profile| format!(" --profile {profile}"));
    let detail = if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    };
    AwsLoginError::new(format!(
        "`aws configure export-credentials{flag}` failed{detail}. Check the profile with `aws configure list`, or pick another"
    ))
}

/// Why an export failed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ExportFailure {
    /// The CLI ran and refused, printing this on stderr.
    Refused(String),
    /// The CLI could not be run, timed out, or printed no credentials:
    /// a sign-in would not help.
    Unrunnable(String),
}

/// Whether the CLI refused an export because the profile's IAM Identity
/// Center session expired or was never started, which `aws sso login`
/// fixes. The CLI says so in a few ways, all naming SSO: "The SSO session
/// associated with this profile has expired or is otherwise invalid",
/// "Error when retrieving token from sso: Token has expired and refresh
/// failed", "Error loading SSO Token: Token for … does not exist".
pub(crate) fn sso_session_expired(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    stderr.contains("sso")
        && ["expired", "aws sso login", "does not exist", "invalid"]
            .iter()
            .any(|sign| stderr.contains(sign))
}

/// Reads what `aws sso login --no-browser` prints into a [`LoginPrompt`].
///
/// The device code flow prints the verification page, then the code, then
/// the page with the code filled in; the authorization code flow prints one
/// URL and waits for the browser to come back to the CLI's listener. So the
/// prompt is ready once a URL with the code arrives, and otherwise once the
/// output goes quiet ([`Self::settle`]) after a URL.
#[derive(Debug, Default)]
pub(crate) struct SsoPromptParser {
    url: Option<String>,
    user_code: Option<String>,
    url_with_code: Option<String>,
}

impl SsoPromptParser {
    /// Reads one line; the prompt when it is complete.
    pub(crate) fn feed(&mut self, line: &str) -> Option<LoginPrompt> {
        let line = line.trim();
        if line.starts_with("https://") && !line.contains(char::is_whitespace) {
            if line.contains("user_code=") {
                self.url_with_code = Some(line.to_owned());
            } else if self.url.is_none() {
                self.url = Some(line.to_owned());
            }
        } else if is_user_code(line) {
            self.user_code = Some(line.to_owned());
        }
        if self.url_with_code.is_some() && (self.user_code.is_some() || self.url.is_some()) {
            return self.settle();
        }
        None
    }

    /// Whether a URL arrived, so a quiet stretch should show it.
    pub(crate) fn pending(&self) -> bool {
        self.url.is_some() || self.url_with_code.is_some()
    }

    /// The prompt from what arrived, when it holds a URL.
    pub(crate) fn settle(&mut self) -> Option<LoginPrompt> {
        let url = self.url.take().or_else(|| self.url_with_code.clone())?;
        Some(match self.user_code.take() {
            Some(code) => LoginPrompt::device_code(
                url,
                code,
                self.url_with_code.take(),
                "Open this URL, enter the code, and approve the AWS CLI's sign-in.",
            ),
            None => {
                LoginPrompt::browser_flow(url, "Open this URL and approve the AWS CLI's sign-in.")
            }
        })
    }
}

/// An IAM Identity Center device code: `ABCD-EFGH`, letters and digits.
fn is_user_code(line: &str) -> bool {
    let mut parts = line.split('-');
    let (Some(first), Some(second), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    [first, second].iter().all(|part| {
        (4..=8).contains(&part.len())
            && part
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    })
}

#[cfg(test)]
#[path = "aws_login_tests.rs"]
mod tests;
