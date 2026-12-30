//! `/login aws-bedrock`: Bedrock sets up from `/login` as Ollama does, with
//! prefilled text fields, and keeps its login in `[providers.aws-bedrock]`.
//!
//! "AWS login" asks for an AWS CLI profile (blank for the CLI's default
//! credentials) and a region, then saves both and has the daemon run the
//! login. The daemon reads them back, checks that the AWS CLI
//! exports credentials for the profile, and runs `aws sso login` when its
//! SSO session expired; that prompt shows as any device-code login's does
//! (`daemon_login.rs`). "Bedrock API key" asks for a region, then the key,
//! as Ollama asks for its address and then a key. Either way a login that
//! does not succeed puts back what was there before ([`HostLogin::undo`]),
//! so it never replaces a working setup.

use rho_providers::{
    auth::{browser::BrowserAvailability, login_dispatch::InteractiveLoginMode},
    model::catalog::LoginTarget,
    provider::{resolve_auth_mode, ProviderAuthKind},
};

use super::{
    custom_provider_login::CustomHostStep, login::SecretInput, App, ComposerMode, DefaultTerminal,
};
use rho_sessions::app::endpoint_login::HostLogin;

/// The region a field offers when neither config nor the environment names
/// one.
const FALLBACK_REGION: &str = "us-east-1";

/// Whether `target` is an AWS login rather than a Bedrock API key.
fn is_aws_login(target: &LoginTarget) -> bool {
    resolve_auth_mode(&target.auth)
        .is_some_and(|(_, mode)| matches!(mode.auth_kind, ProviderAuthKind::AwsCli { .. }))
}

/// The profile a typed field names: `None` for a blank one, the CLI's
/// default credentials.
pub(super) fn profile_from_field(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// The region a field starts with: the one config records, then
/// `AWS_REGION`, then `AWS_DEFAULT_REGION`, then [`FALLBACK_REGION`].
pub(super) fn region_prefill(
    configured: Option<&str>,
    env: impl Fn(&str) -> Option<String>,
) -> String {
    configured
        .map(str::to_owned)
        .or_else(|| env("AWS_REGION"))
        .or_else(|| env("AWS_DEFAULT_REGION"))
        .filter(|region| !region.trim().is_empty())
        .unwrap_or_else(|| FALLBACK_REGION.to_owned())
}

/// How `aws sso login` runs when the profile needs it: the browser
/// redirect where this machine has a browser, else the device code.
fn sso_mode() -> InteractiveLoginMode {
    match BrowserAvailability::from_process() {
        BrowserAvailability::Graphical => InteractiveLoginMode::Browser,
        BrowserAvailability::Headless => InteractiveLoginMode::Device,
    }
}

/// An AWS login whose fields are filled in, ready to start.
pub(super) struct AwsSignIn {
    host: HostLogin,
    target: LoginTarget,
}

impl App {
    /// Starts `target`'s Bedrock login: an AWS login's profile field, or an
    /// API key's region field.
    pub(super) fn start_bedrock_login(&mut self, target: LoginTarget) {
        let Some(config) = self.config_or_error() else {
            self.set_status("login failed");
            return;
        };
        let (region, profile) = config.providers.bedrock_login().unwrap_or_default();
        if is_aws_login(&target) {
            let profile = profile.unwrap_or_default().to_owned();
            self.edit_bedrock_step(
                CustomHostStep::BedrockProfile { target },
                profile,
                "enter the AWS profile, or leave blank for the default credentials",
            );
        } else {
            let region = region_prefill(region, |name| std::env::var(name).ok());
            self.edit_bedrock_step(
                CustomHostStep::BedrockRegion {
                    target,
                    profile: None,
                },
                region,
                "enter the AWS region for Bedrock",
            );
        }
    }

    /// The profile field was submitted: the region field follows.
    pub(super) fn submit_bedrock_profile(&mut self, target: LoginTarget, value: String) {
        let profile = profile_from_field(&value);
        if let Some(Err(error)) = profile
            .as_deref()
            .map(rho_providers::auth::aws_login::validate_profile)
        {
            self.fail_sign_in("login failed", error.to_string());
            self.edit_bedrock_step(
                CustomHostStep::BedrockProfile { target },
                value,
                "login failed",
            );
            return;
        }
        let configured = self.config_or_error().and_then(|config| {
            let (region, recorded) = config.providers.bedrock_login()?;
            region
                .map(str::to_owned)
                .filter(|_| recorded == profile.as_deref())
        });
        let region = region_prefill(configured.as_deref(), |name| std::env::var(name).ok());
        self.edit_bedrock_step(
            CustomHostStep::BedrockRegion { target, profile },
            region,
            "enter the AWS region for Bedrock",
        );
    }

    /// The region field was submitted: an API key's key field follows, while
    /// an AWS login is ready for [`Self::start_aws_sign_in`].
    pub(super) fn submit_bedrock_region(
        &mut self,
        target: LoginTarget,
        profile: Option<String>,
        value: String,
    ) -> Option<AwsSignIn> {
        let region = value.trim().to_owned();
        let aws_login = is_aws_login(&target);
        let repository = &self.info.services.config_repository;
        let prepared = if aws_login {
            HostLogin::bedrock_aws(repository, target.clone(), profile.as_deref(), &region)
        } else {
            HostLogin::bedrock_key(repository, target.clone(), &region)
        };
        let (host, target) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                self.fail_sign_in("login failed", format!("{error:#}"));
                self.edit_bedrock_step(
                    CustomHostStep::BedrockRegion { target, profile },
                    value,
                    "login failed",
                );
                return None;
            }
        };
        if !aws_login {
            // A key already saved stays when the field is left blank.
            let has_key =
                rho_providers::auth::login_dispatch::ProviderAuthentication::has_stored_credentials(
                    self.credential_store.as_ref(),
                    &target.auth,
                )
                .unwrap_or(false);
            let secret = SecretInput::host_requiring_key(target, host, !has_key);
            self.set_status(secret.prompt());
            self.input_ui
                .set_composer(ComposerMode::SecretInput(secret));
            return None;
        }
        self.input_ui.set_composer(ComposerMode::Input);
        Some(AwsSignIn { host, target })
    }

    /// Has the daemon run `sign_in`, whose profile and region are saved for
    /// it to read and taken back unless it succeeds.
    pub(super) async fn start_aws_sign_in(
        &mut self,
        sign_in: AwsSignIn,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let AwsSignIn { host, target } = sign_in;
        self.start_daemon_login(target, "AWS", sso_mode(), Some(host), terminal)
            .await
    }

    fn edit_bedrock_step(&mut self, step: CustomHostStep, value: String, status: &str) {
        self.input_ui.set_composer(ComposerMode::TextInput(
            super::text_input::TextInput::custom_host(step, value),
        ));
        self.set_status(status);
    }
}

#[cfg(test)]
#[path = "bedrock_login_tests.rs"]
mod tests;
