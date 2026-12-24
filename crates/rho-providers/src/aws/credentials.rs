//! The standard AWS credential chain, in the order the AWS CLI uses:
//!
//! 1. `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` (with `AWS_SESSION_TOKEN`).
//! 2. The selected profile in the shared files: IAM Identity Center (SSO)
//!    through the `aws sso login` token cache, static keys, or
//!    `credential_process`.
//! 3. Container credentials (`AWS_CONTAINER_CREDENTIALS_*`).
//! 4. EC2 instance metadata (IMDSv2), unless `AWS_EC2_METADATA_DISABLED`.
//!
//! A profile that assumes a role (`role_arn`) or uses a web identity token is
//! refused with a message instead of being skipped, so a request never runs
//! as a different identity than the profile names.

use std::{
    fmt,
    time::{Duration, SystemTime},
};

use tokio::sync::Mutex;

use super::{
    profile::{Profile, ProfileFiles},
    sources, AwsEnvironment, ProfileChoice,
};
use crate::model::ModelError;

/// Credentials this close to expiry are fetched again before use.
const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);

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

/// How a profile supplies credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProfileSource {
    Static(AwsCredentials),
    Sso(SsoProfile),
    Process(String),
    /// A source Rho does not run, with the reason shown to the user.
    Unsupported(&'static str),
    /// The profile has no credential keys; the chain goes on.
    Empty,
}

/// The IAM Identity Center keys of one profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SsoProfile {
    pub(crate) start_url: String,
    pub(crate) region: String,
    pub(crate) account_id: String,
    pub(crate) role_name: String,
}

/// Classifies `profile` the way the AWS CLI orders its providers: role
/// assumption and web identity first, then SSO, static keys, and
/// `credential_process`.
pub(crate) fn profile_source(profile: &Profile, files: &ProfileFiles) -> ProfileSource {
    if profile.get("role_arn").is_some() {
        return ProfileSource::Unsupported(
            "assuming a role from an AWS profile (role_arn) is not supported; use a profile with SSO, static keys, or credential_process",
        );
    }
    if profile.get("web_identity_token_file").is_some() {
        return ProfileSource::Unsupported(
            "web identity AWS profiles are not supported; export the role's credentials instead",
        );
    }
    if profile.get("sso_account_id").is_some() || profile.get("sso_session").is_some() {
        let session = profile
            .get("sso_session")
            .and_then(|name| files.sso_session(name));
        let read = |key: &str| {
            session
                .as_ref()
                .and_then(|session| session.get(key))
                .or_else(|| profile.get(key))
                .map(str::to_owned)
        };
        return match (
            read("sso_start_url"),
            read("sso_region"),
            profile.get("sso_account_id"),
            profile.get("sso_role_name"),
        ) {
            (Some(start_url), Some(region), Some(account_id), Some(role_name)) => {
                ProfileSource::Sso(SsoProfile {
                    start_url,
                    region,
                    account_id: account_id.to_owned(),
                    role_name: role_name.to_owned(),
                })
            }
            _ => ProfileSource::Unsupported(
                "the AWS SSO profile is incomplete; it needs sso_start_url, sso_region, sso_account_id, and sso_role_name",
            ),
        };
    }
    if let (Some(access_key_id), Some(secret_access_key)) = (
        profile.get("aws_access_key_id"),
        profile.get("aws_secret_access_key"),
    ) {
        return ProfileSource::Static(AwsCredentials::new(
            access_key_id,
            secret_access_key,
            profile.get("aws_session_token").map(str::to_owned),
            None,
        ));
    }
    if let Some(command) = profile.get("credential_process") {
        return ProfileSource::Process(command.to_owned());
    }
    ProfileSource::Empty
}

/// Resolves and caches credentials for one environment.
pub(crate) struct CredentialChain {
    env: AwsEnvironment,
    client: reqwest::Client,
    cached: Mutex<Option<AwsCredentials>>,
}

impl CredentialChain {
    pub(crate) fn new(env: AwsEnvironment, client: reqwest::Client) -> Self {
        Self {
            env,
            client,
            cached: Mutex::new(None),
        }
    }

    /// Cached credentials while they stay usable, else a fresh resolve.
    pub(crate) async fn credentials(&self) -> Result<AwsCredentials, ModelError> {
        let mut cached = self.cached.lock().await;
        if let Some(credentials) = cached
            .as_ref()
            .filter(|credentials| credentials.usable_at(SystemTime::now()))
        {
            return Ok(credentials.clone());
        }
        let credentials = self.resolve().await?;
        *cached = Some(credentials.clone());
        Ok(credentials)
    }

    async fn resolve(&self) -> Result<AwsCredentials, ModelError> {
        let env = &self.env;
        if let (Some(access_key_id), Some(secret_access_key)) = (
            env.get("AWS_ACCESS_KEY_ID"),
            env.get("AWS_SECRET_ACCESS_KEY"),
        ) {
            return Ok(AwsCredentials::new(
                access_key_id,
                secret_access_key,
                env.get("AWS_SESSION_TOKEN").map(str::to_owned),
                None,
            ));
        }
        let files = ProfileFiles::load(env);
        let (name, choice) = env.profile();
        match files.profile(name) {
            Some(profile) => match profile_source(&profile, &files) {
                ProfileSource::Static(credentials) => return Ok(credentials),
                ProfileSource::Sso(sso) => {
                    return sources::sso(&self.client, env, name, &sso).await;
                }
                ProfileSource::Process(command) => return sources::process(&command).await,
                ProfileSource::Unsupported(reason) => {
                    return Err(ModelError::Credentials(reason.into()));
                }
                ProfileSource::Empty => {}
            },
            None if choice == ProfileChoice::Named => {
                return Err(ModelError::Credentials(format!(
                    "AWS profile '{name}' is not in the AWS config or credentials file"
                )));
            }
            None => {}
        }
        if let Some(credentials) = sources::container(&self.client, env).await? {
            return Ok(credentials);
        }
        if !env
            .get("AWS_EC2_METADATA_DISABLED")
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        {
            if let Some(credentials) = sources::instance_metadata(&self.client, env).await {
                return Ok(credentials);
            }
        }
        Err(ModelError::Credentials(
            "no AWS credentials found; set AWS_PROFILE or AWS_ACCESS_KEY_ID, run `aws sso login`, or configure the default profile".into(),
        ))
    }
}

#[cfg(test)]
#[path = "credentials_tests.rs"]
mod tests;
