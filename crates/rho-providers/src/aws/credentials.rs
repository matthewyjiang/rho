//! AWS credentials from the AWS CLI.
//!
//! Rho does not resolve AWS credentials itself. It runs
//! `aws configure export-credentials --format process`, which prints the
//! credentials the CLI would use for the selected profile from whatever
//! source the profile names: IAM Identity Center, a role to assume, static
//! keys, `credential_process`, or container or instance credentials. The
//! application runs the CLI ([`AwsCli`]) with the caller's whole
//! environment. Requests that need credentials while it runs wait for that
//! one run, which stops when they all stop waiting, and its output is cached
//! until shortly before the credentials expire, or until Bedrock refuses
//! them.

use std::{
    fmt,
    sync::Arc,
    time::{Duration, SystemTime},
};

use futures_util::FutureExt as _;
use serde::Deserialize;

use super::AwsEnvironment;
use crate::{
    auth::{
        aws_cli::{self, AwsCli, AwsCliFailure, AwsCliFailureKind, AwsCliRun},
        single_flight::SingleFlight,
    },
    model::ModelError,
};

/// Credentials this close to expiry are exported again before use.
const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);
/// How long the CLI may take, which covers a role it assumes or a
/// `credential_process` it runs.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(60);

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

/// Reads what an export printed. The error never quotes it.
pub(crate) fn parse_process_output(stdout: &[u8]) -> Result<AwsCredentials, String> {
    let output: ProcessOutput = serde_json::from_slice(stdout)
        .map_err(|_| "the AWS CLI did not print version 1 credentials JSON")?;
    if output.version != 1 {
        return Err(format!(
            "the AWS CLI printed credentials version {}; only version 1 is supported",
            output.version
        ));
    }
    let expires_at = output
        .expiration
        .as_deref()
        .map(|value| {
            chrono::DateTime::parse_from_rfc3339(value)
                .map(SystemTime::from)
                .map_err(|_| "the AWS CLI printed an unreadable Expiration")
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

/// Exports `profile`'s credentials once, with `env`.
pub(crate) async fn export(
    cli: &dyn AwsCli,
    env: &AwsEnvironment,
    profile: Option<&str>,
) -> Result<AwsCredentials, AwsCliFailure> {
    let run = AwsCliRun {
        arguments: export_arguments(profile)
            .into_iter()
            .map(str::to_owned)
            .collect(),
        environment: env.full().map(<[_]>::to_vec),
        deadline: EXPORT_TIMEOUT,
        lines: None,
    };
    let stdout = aws_cli::run_to_success(cli, run).await?;
    parse_process_output(&stdout).map_err(|message| AwsCliFailure {
        message,
        kind: AwsCliFailureKind::Failed,
    })
}

/// Exports and caches the AWS credentials of one environment and profile.
pub(crate) struct AwsCliCredentials {
    cli: Arc<dyn AwsCli>,
    env: AwsEnvironment,
    /// The profile `--profile` names. `None` leaves the choice to the CLI,
    /// which reads `AWS_PROFILE`.
    profile: Option<String>,
    flight: SingleFlight<AwsCredentials>,
}

impl AwsCliCredentials {
    pub(crate) fn new(cli: Arc<dyn AwsCli>, env: AwsEnvironment, profile: Option<String>) -> Self {
        Self {
            cli,
            env,
            profile,
            flight: SingleFlight::stopping_when_unwaited(),
        }
    }

    /// Cached credentials while they stay usable, else a fresh export.
    pub(crate) async fn credentials(&self) -> Result<Arc<AwsCredentials>, ModelError> {
        let now = SystemTime::now();
        let (cli, env, profile) = (
            Arc::clone(&self.cli),
            self.env.clone(),
            self.profile.clone(),
        );
        let run = move || {
            async move {
                export(cli.as_ref(), &env, profile.as_deref())
                    .await
                    .map_err(|failure| sign_in_failure(failure, profile.as_deref()))
            }
            .boxed()
        };
        self.flight
            .get(|kept| kept.usable_at(now), run)
            .await
            .map_err(|why| ModelError::SignIn(why.to_string()))
    }

    /// Forgets the cached credentials, which Bedrock refused, so the next
    /// request exports again.
    pub(crate) fn forget(&self) {
        self.flight.forget();
    }
}

/// What a request that got no credentials for `profile` fails with. Every
/// client shows it, so it names no way to sign in that only one of them has.
fn sign_in_failure(
    AwsCliFailure { message, kind }: AwsCliFailure,
    profile: Option<&str>,
) -> String {
    match kind {
        AwsCliFailureKind::NotRun => message,
        AwsCliFailureKind::SsoSessionExpired => {
            let of_profile =
                profile.map_or_else(String::new, |profile| format!(" of profile `{profile}`"));
            format!("the AWS login{of_profile} expired. Sign in to AWS Bedrock again")
        }
        AwsCliFailureKind::Failed => format!("{message}. Sign in to AWS Bedrock again"),
    }
}

#[cfg(test)]
#[path = "credentials_tests.rs"]
mod tests;
