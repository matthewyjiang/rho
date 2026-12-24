//! The AWS login of `aws-bedrock` (`aws-login`): check that the AWS CLI
//! exports credentials for a profile, and sign in to IAM Identity Center
//! with `aws sso login` when the profile's session expired.
//!
//! Rho still resolves no AWS credentials itself. Every step runs the AWS
//! CLI ([`AwsCli`]) with the whole environment of whoever signs in, and
//! nothing it prints is kept: the login records only the profile and region
//! (in config), and requests export credentials again as they always do.
//!
//! [`AwsLogin::start`] exports once. When that works the login is done and
//! shows no prompt. When it fails because the SSO session expired, it starts
//! `aws sso login --no-browser` and returns once the CLI printed the page to
//! open and any device code ([`SsoPromptParser`]), with what is left: waiting
//! for the person, then one more export.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use futures_util::FutureExt as _;
use tokio::sync::mpsc;

use super::{
    aws_cli::{self, AwsCli, AwsCliFailure, AwsCliFailureKind, AwsCliRun},
    login_dispatch::InteractiveLoginMode,
    login_prompt::LoginPrompt,
};
use crate::{
    aws::{self, credentials::export, AwsEnvironment},
    credentials::CredentialStore,
    model::ModelError,
};

/// How long the CLI may take to read a setting.
const CLI_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a person has to finish `aws sso login`. IAM Identity Center's
/// device codes last ten minutes.
const SSO_LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How long `aws sso login` may take to print the page to open, which it
/// asks IAM Identity Center for first.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `aws sso login` may stay quiet after printing a URL before the
/// prompt is shown without the rest (a code, or a URL with the code).
const PROMPT_SETTLE: Duration = Duration::from_millis(1500);

/// Why an AWS login failed, in rho's words, which never repeat what the CLI
/// printed.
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

/// The region `store`'s party names in `AWS_REGION`, or `AWS_DEFAULT_REGION`.
/// `None` when neither is set to one that can be a region.
pub fn environment_region(store: &dyn CredentialStore) -> Option<String> {
    let env = AwsEnvironment::of_store(store);
    let region = env.region()?;
    validate_region(region).ok().map(|()| region.to_owned())
}

/// The AWS CLI as whoever signs in runs it.
#[derive(Clone)]
pub struct AwsLogin {
    cli: Arc<dyn AwsCli>,
    env: AwsEnvironment,
}

impl AwsLogin {
    /// The CLI with the environment of whoever `store` belongs to: the
    /// signing-in client's, for a daemon.
    pub fn for_store(store: &dyn CredentialStore) -> Self {
        Self {
            cli: aws_cli::aws_cli(),
            env: AwsEnvironment::of_store(store),
        }
    }

    fn run(&self, arguments: Vec<&str>, deadline: Duration) -> AwsCliRun {
        AwsCliRun {
            arguments: arguments.into_iter().map(str::to_owned).collect(),
            environment: self.env.full().map(<[_]>::to_vec),
            deadline,
            lines: None,
        }
    }

    /// The region a login to `profile` uses when config names none:
    /// `AWS_REGION`, then `AWS_DEFAULT_REGION`, then the profile's `region`
    /// (`aws configure get region`). `None` when none is set or valid.
    pub async fn default_region(&self, profile: Option<&str>) -> Option<String> {
        let region = match self.env.region() {
            Some(region) => region.to_owned(),
            None => {
                let mut arguments = vec!["configure", "get", "region"];
                if let Some(profile) = profile {
                    validate_profile(profile).ok()?;
                    arguments.extend(["--profile", profile]);
                }
                let run = self.run(arguments, CLI_TIMEOUT);
                // It exits 1 when the profile sets no region.
                let printed = aws_cli::run_to_success(self.cli.as_ref(), run).await.ok()?;
                String::from_utf8_lossy(&printed).trim().to_owned()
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
        let Err(failure) = self.export(profile).await else {
            return Ok(AwsLoginStart::SignedIn);
        };
        if failure.kind != AwsCliFailureKind::SsoSessionExpired {
            return Err(failed_export(profile, failure));
        }
        let (prompt, signed_in) = self.sso_login(profile, mode).await?;
        let login = self.clone();
        let profile = profile.map(str::to_owned);
        let finish = Box::pin(async move {
            signed_in.await?;
            login.export(profile.as_deref()).await.map_err(|failure| {
                AwsLoginError::new(format!(
                    "the SSO login finished, but {}",
                    failed_export(profile.as_deref(), failure)
                ))
            })
        });
        Ok(AwsLoginStart::SsoLogin { prompt, finish })
    }

    /// Whether the CLI exports credentials for `profile`, which are parsed
    /// to be sure and then dropped.
    async fn export(&self, profile: Option<&str>) -> Result<(), AwsCliFailure> {
        export(self.cli.as_ref(), &self.env, profile)
            .await
            .map(drop)
    }

    /// Starts `aws sso login --no-browser` for `profile` and reads its
    /// output until it printed a prompt. Returns the prompt and the wait for
    /// the CLI to end, which stops it when dropped.
    async fn sso_login(
        &self,
        profile: Option<&str>,
        mode: InteractiveLoginMode,
    ) -> Result<(LoginPrompt, SsoSignIn), AwsLoginError> {
        let (lines, printed) = mpsc::unbounded_channel();
        let run = AwsCliRun {
            lines: Some(lines),
            ..self.run(sso_login_arguments(profile, mode), SSO_LOGIN_TIMEOUT)
        };
        let cli = Arc::clone(&self.cli);
        let mut ended = async move {
            aws_cli::run_to_success(cli.as_ref(), run)
                .await
                .map(drop)
                .map_err(|failure| AwsLoginError(failure.message))
        }
        .boxed();
        let prompt = tokio::time::timeout(PROMPT_TIMEOUT, async {
            let mut prompt = std::pin::pin!(read_prompt(printed));
            tokio::select! {
                // What it printed before it ended still counts.
                biased;
                prompt = &mut prompt => Ok::<_, AwsLoginError>((prompt, None)),
                ended = &mut ended => Ok((prompt.await, Some(ended?))),
            }
        })
        .await
        .map_err(|_| {
            AwsLoginError::new(format!(
                "`aws sso login` showed no page to sign in on within {} seconds; run it in a terminal to see why",
                PROMPT_TIMEOUT.as_secs()
            ))
        })?;
        let (prompt, already_ended) = prompt?;
        match (prompt, already_ended) {
            (Some(prompt), None) => Ok((prompt, ended)),
            (Some(prompt), Some(())) => Ok((prompt, Box::pin(async { Ok(()) }))),
            // Its output closed without a page, so it is ending.
            (None, None) => {
                ended.await?;
                Err(no_page())
            }
            (None, Some(())) => Err(no_page()),
        }
    }
}

fn no_page() -> AwsLoginError {
    AwsLoginError::new("`aws sso login` ended without showing a page to sign in on")
}

/// The prompt `aws sso login` prints: once complete, once the output goes
/// quiet after a URL, or once it ends. `None` when it printed no URL.
async fn read_prompt(mut lines: mpsc::UnboundedReceiver<String>) -> Option<LoginPrompt> {
    let mut parser = SsoPromptParser::default();
    loop {
        let line = if parser.pending() {
            match tokio::time::timeout(PROMPT_SETTLE, lines.recv()).await {
                Ok(line) => line,
                Err(_) => return parser.settle(),
            }
        } else {
            lines.recv().await
        };
        match line {
            Some(line) => {
                if let Some(prompt) = parser.feed(&line) {
                    return Some(prompt);
                }
            }
            None => return parser.settle(),
        }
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

/// An export that failed for a reason a sign-in would not fix, and where to
/// see that reason, which rho does not repeat.
fn failed_export(profile: Option<&str>, failure: AwsCliFailure) -> AwsLoginError {
    if failure.kind == AwsCliFailureKind::NotRun {
        return AwsLoginError(failure.message);
    }
    let flag = profile.map_or_else(String::new, |profile| format!(" --profile {profile}"));
    AwsLoginError::new(format!(
        "{}. Run `aws sts get-caller-identity{flag}` in a terminal to see why, or pick another profile",
        failure.message
    ))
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
