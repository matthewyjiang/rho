//! Driving a provider's interactive login, for the host that runs one in
//! its own process: the daemon's `rho/auth/login` (#1662).
//!
//! [`approve`] runs the provider's flow until the provider approves it, or
//! for Bedrock's AWS login checks the AWS CLI's credentials, signing in to
//! IAM Identity Center when they expired;
//! dropping its future cancels the login, which closes a browser login's
//! callback port, so the daemon races it against a cancel. [`Approval::save`]
//! then saves what the provider approved. Each host keeps how it shows the
//! prompt, where it runs the save, and what it reports.

use rho_providers::{
    auth::{
        aws_login::{self, AwsLogin, AwsLoginStart},
        browser::BrowserAvailability,
        login_dispatch::{
            AuthenticationError, CompletedAuthentication, InteractiveLoginCompletion,
            InteractiveLoginMode, ProviderAuthentication, UnconfirmedAuthentication,
        },
        login_prompt::LoginPrompt,
    },
    provider::ProviderDescriptor,
};

use rho_sessions::{
    app::{config_repository::ConfigRepository, endpoint_login},
    config::LoginRecord,
};

/// The flow a login to `auth` runs: the device code when `device_auth`
/// asks for it, else the one the provider prefers where a browser is
/// `availability`.
pub(in crate::app) fn mode(
    auth: &str,
    device_auth: bool,
    availability: BrowserAvailability,
) -> InteractiveLoginMode {
    if device_auth {
        InteractiveLoginMode::Device
    } else {
        ProviderAuthentication::preferred_mode(auth, availability)
    }
}

/// Starts `auth`'s login in `mode` for whoever `credentials` belong to,
/// opening the browser only where `availability` allows, hands its prompt
/// to `show`, and waits until the provider approves it. Dropping the future
/// cancels the login.
pub(in crate::app) async fn approve(
    credentials: &dyn rho_providers::credentials::CredentialStore,
    auth: &str,
    mode: InteractiveLoginMode,
    availability: BrowserAvailability,
    aws: Option<&AwsLoginTarget>,
    show: impl FnOnce(LoginPrompt),
) -> Result<Approval, AuthenticationError> {
    if let Some(aws) = aws {
        return approve_aws(credentials, aws, mode, show).await;
    }
    let login =
        ProviderAuthentication::start_interactive_login(credentials, auth, mode, availability)
            .await?;
    show(login.prompt);
    match login.completion {
        InteractiveLoginCompletion::Confirm(completion) => {
            completion.await.map(Approval::Confirmed)
        }
        InteractiveLoginCompletion::Unconfirmed { authentication, .. } => {
            Ok(Approval::Unconfirmed(authentication))
        }
    }
}

/// What an AWS login signs in to: the profile and region
/// `[providers.aws-bedrock]` records, either left to the environment when
/// it records none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct AwsLoginTarget {
    pub(in crate::app) profile: Option<String>,
    pub(in crate::app) region: Option<String>,
    /// The table as the login found it, so one changed since is not
    /// overwritten.
    pub(in crate::app) recorded: Option<LoginRecord>,
}

/// An AWS login: finished at once when the AWS CLI exports credentials for
/// the profile, else after `aws sso login`, whose page and code go to
/// `show`. A region the table lacks comes from the AWS settings, so it can
/// be recorded.
async fn approve_aws(
    credentials: &dyn rho_providers::credentials::CredentialStore,
    target: &AwsLoginTarget,
    mode: InteractiveLoginMode,
    show: impl FnOnce(LoginPrompt),
) -> Result<Approval, AuthenticationError> {
    let flow = |error: aws_login::AwsLoginError| AuthenticationError::Flow(error.to_string());
    let cli = AwsLogin::for_store(credentials);
    let profile = target.profile.as_deref();
    let region = match &target.region {
        Some(region) => region.clone(),
        None => cli.default_region(profile).await.ok_or_else(|| {
            AuthenticationError::Flow(
                "no AWS region; choose one for AWS Bedrock, or set AWS_REGION".into(),
            )
        })?,
    };
    match cli.start(profile, mode).await.map_err(flow)? {
        AwsLoginStart::SignedIn => {}
        AwsLoginStart::SsoLogin { prompt, finish } => {
            show(prompt);
            finish.await.map_err(flow)?;
        }
    }
    Ok(Approval::Aws(AwsLoginTarget {
        profile: target.profile.clone(),
        region: Some(region),
        recorded: target.recorded.clone(),
    }))
}

/// What a provider approved, to save.
pub(in crate::app) enum Approval {
    Confirmed(CompletedAuthentication),
    /// The provider sends no confirmation (Ollama Cloud's device key), so
    /// the login works once the user did what its prompt says.
    Unconfirmed(UnconfirmedAuthentication),
    /// The AWS CLI exports credentials for this profile, in this region.
    Aws(AwsLoginTarget),
}

impl Approval {
    /// Saves it to `credentials`, those of whoever signed in, and records
    /// the login of `descriptor`'s provider when it is logged in through its
    /// endpoint (Ollama) in `repository`'s config. Blocks on both.
    pub(in crate::app) fn save(
        self,
        descriptor: ProviderDescriptor,
        repository: &ConfigRepository,
        credentials: &dyn rho_providers::credentials::CredentialStore,
    ) -> anyhow::Result<()> {
        match self {
            Self::Confirmed(completed) => completed.save(credentials)?,
            Self::Unconfirmed(authentication) => authentication.accept(credentials)?,
            // Nothing is saved: the AWS CLI keeps the session. The profile
            // and region are recorded, as they already are unless the
            // environment chose them.
            Self::Aws(target) => {
                let region = target.region.as_deref().unwrap_or_default();
                let changed = repository.update(|config| {
                    let name = descriptor.name;
                    let current = config.providers.login_record(name);
                    let mut approved = config.providers.clone();
                    approved.set_bedrock_aws_login(target.profile.as_deref(), region)?;
                    if approved.login_record(name) == current {
                        return Ok(false);
                    }
                    anyhow::ensure!(
                        current == target.recorded,
                        "{name} changed during the login; start again"
                    );
                    config.providers = approved;
                    Ok(true)
                })??;
                if changed {
                    rho_sessions::credential_store::AppCredentialStore::note_changed();
                }
                return Ok(());
            }
        }
        endpoint_login::record(repository, descriptor)
    }
}

#[cfg(test)]
#[path = "drive_tests.rs"]
mod tests;
