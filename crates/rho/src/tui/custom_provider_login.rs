//! `/login` onboarding for OpenAI-compatible hosts that persist an API base.
//!
//! Custom hosts pick Chat Completions or Responses from the provider picker,
//! then collect a name, a URL, and an optional key. Built-in hosts that
//! [`provider::ProviderDescriptor::collects_login_endpoint`] start on the URL
//! step. The name and URL steps reuse the shared [`TextInput`] overlay and
//! carry their own state in [`CustomHostStep`], so that widget stays a plain
//! line editor.

use rho_providers::{model::catalog::LoginTarget, provider, provider::OpenAiCompatibleApi};

use super::{
    bedrock_login::AwsSignIn,
    login::{KeyLogin, SecretInput},
    text_input::TextInput,
    App, ComposerMode, Entry, InlineChoice, InlineChoiceModal, InlineChoiceOption,
    InlineChoicePending, PickerItem,
};
use crate::{
    app::endpoint_login::{HostLogin, ProxyLogin},
    config::ProxySetup,
};

/// Keep the proposed inference base for the monitor association, even if
/// config changes between the login and the daemon's inspection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ProxySignIn {
    pub(super) login: ProxyLogin,
    pub(super) base: String,
}

/// Picker value for a new Chat Completions host.
///
/// Underscore-prefixed so it cannot collide with a validated host name, which
/// must start with a lowercase letter.
pub(super) const NEW_CUSTOM_CHAT_COMPLETIONS_HOST_VALUE: &str = "_custom-chat-completions";
/// Picker value for a new Responses host.
pub(super) const NEW_CUSTOM_RESPONSES_HOST_VALUE: &str = "_custom-responses";

const CUSTOM_CHAT_COMPLETIONS_LOGIN_LABEL: &str = "Custom · Chat Completions";
const CUSTOM_RESPONSES_LOGIN_LABEL: &str = "Custom · Responses";
const CUSTOM_CHAT_COMPLETIONS_LOGIN_DETAIL: &str =
    "POST {base}/chat/completions. Name the host, set its URL, and optionally store an API key.";
const CUSTOM_RESPONSES_LOGIN_DETAIL: &str =
    "POST {base}/responses. Name the host, set its URL, and optionally store an API key.";

const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8000/v1";

/// Which field of the wizard the shared text overlay is currently editing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CustomHostStep {
    /// Provider name, carrying the wire API chosen in the login picker.
    Name {
        api: OpenAiCompatibleApi,
    },
    /// Base URL for a new custom host, carrying the same wire API.
    CustomUrl {
        name: String,
        api: OpenAiCompatibleApi,
    },
    /// Base URL for a built-in that only persists an endpoint.
    BuiltinUrl {
        name: String,
    },
    ProxyUrl(Box<ProxySetup>),
    /// The AWS CLI profile of Bedrock's AWS login; blank for the CLI's
    /// default credentials (`bedrock_login.rs`).
    BedrockProfile {
        target: LoginTarget,
    },
    /// Bedrock's region, after an AWS login's profile or before an API key.
    BedrockRegion {
        target: LoginTarget,
        profile: Option<String>,
    },
}

impl CustomHostStep {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Name { .. } => "provider name",
            Self::CustomUrl { .. } | Self::BuiltinUrl { .. } | Self::ProxyUrl(_) => "base URL",
            Self::BedrockProfile { .. } => "AWS profile",
            Self::BedrockRegion { .. } => "AWS region",
        }
    }
}

/// Wire API encoded in a custom-host picker value, if this is one.
pub(super) fn parse_custom_host_api(value: &str) -> Option<OpenAiCompatibleApi> {
    match value {
        NEW_CUSTOM_CHAT_COMPLETIONS_HOST_VALUE => Some(OpenAiCompatibleApi::ChatCompletions),
        NEW_CUSTOM_RESPONSES_HOST_VALUE => Some(OpenAiCompatibleApi::Responses),
        _ => None,
    }
}

/// Top-level `/login` rows for creating a host that does not exist yet.
pub(super) fn login_group_items() -> [PickerItem; 2] {
    [
        PickerItem {
            detail: Some(CUSTOM_CHAT_COMPLETIONS_LOGIN_DETAIL.into()),
            ..PickerItem::new(
                CUSTOM_CHAT_COMPLETIONS_LOGIN_LABEL.into(),
                NEW_CUSTOM_CHAT_COMPLETIONS_HOST_VALUE.into(),
            )
        },
        PickerItem {
            detail: Some(CUSTOM_RESPONSES_LOGIN_DETAIL.into()),
            ..PickerItem::new(
                CUSTOM_RESPONSES_LOGIN_LABEL.into(),
                NEW_CUSTOM_RESPONSES_HOST_VALUE.into(),
            )
        },
    ]
}

impl App {
    pub(super) fn start_proxy_login(&mut self) -> bool {
        match self
            .info
            .services
            .config_repository
            .load()
            .and_then(|config| ProxySetup::start(&config.providers))
        {
            Ok(None) => return false,
            Ok(Some(setup)) => {
                let value = setup.base().to_owned();
                self.edit_custom_host_step(
                    CustomHostStep::ProxyUrl(Box::new(setup)),
                    value,
                    "enter the CLIProxyAPI base URL",
                );
            }
            Err(err) => self.proxy_login_error(err),
        }
        true
    }

    fn choose_proxy_api(
        &mut self,
        mut setup: Box<ProxySetup>,
        value: String,
    ) -> anyhow::Result<()> {
        if let Err(err) = setup.set_base(&value) {
            return self.retry_custom_host_step(CustomHostStep::ProxyUrl(setup), value, err);
        }
        let mut choice = InlineChoice::new(
            "Select CLIProxyAPI request format",
            setup.base(),
            vec![
                InlineChoiceOption::available("responses", '1', "Responses", ""),
                InlineChoiceOption::available("chat-completions", '2', "Chat Completions", ""),
            ],
        )?;
        if setup.api() == OpenAiCompatibleApi::ChatCompletions {
            choice.focus_option(1);
        }
        self.input_ui
            .set_composer(ComposerMode::InlineChoice(InlineChoiceModal {
                choice,
                pending: InlineChoicePending::ProxyApi(setup),
                parent_picker: None,
            }));
        Ok(())
    }

    pub(super) fn select_proxy_api(&mut self, mut setup: ProxySetup, value: &str) {
        let base = setup.base().to_owned();
        let prepared = setup
            .set_api(value)
            .and_then(|()| ProxyLogin::prepare(&self.info.services.config_repository, setup));
        match prepared {
            Ok(login) => {
                self.set_status(login.prompt());
                self.input_ui
                    .set_composer(ComposerMode::SecretInput(SecretInput::proxy(ProxySignIn {
                        login,
                        base,
                    })));
            }
            Err(err) => self.proxy_login_error(err),
        }
    }

    pub(super) fn proxy_login_error(&mut self, error: anyhow::Error) {
        self.restore_after_cancelled_login();
        self.fail_sign_in(
            "login failed",
            format!("could not configure CLIProxyAPI: {error:#}"),
        );
    }

    pub(super) fn start_custom_provider_onboarding(&mut self, api: OpenAiCompatibleApi) {
        self.edit_custom_host_step(
            CustomHostStep::Name { api },
            String::new(),
            "name the custom provider",
        );
    }

    /// Opens the URL step for a built-in that persists its API base from `/login`.
    pub(super) fn start_endpoint_onboarding(&mut self, provider: &str) {
        match self.endpoint_prefill(provider) {
            Ok(prefill) => self.edit_custom_host_step(
                CustomHostStep::BuiltinUrl {
                    name: provider.to_string(),
                },
                prefill,
                "enter the API base URL",
            ),
            Err(err) => self.fail_sign_in(
                "login failed",
                format!("could not load config before login: {err:#}"),
            ),
        }
    }

    fn endpoint_prefill(&self, provider: &str) -> anyhow::Result<String> {
        let config = self.info.services.config_repository.load()?;
        Ok(config
            .resolved_provider_endpoint(provider)
            .map(|url| url.to_string())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string()))
    }

    /// Opens one wizard step, seeded with `value` so a rejected entry survives.
    fn edit_custom_host_step(&mut self, step: CustomHostStep, value: String, status: &'static str) {
        self.input_ui
            .set_composer(ComposerMode::TextInput(TextInput::custom_host(step, value)));
        self.set_status(status);
    }

    /// Takes `value` for `step` and opens the next one. The last step of
    /// Bedrock's AWS login hands back the login to start.
    pub(super) fn submit_custom_host_step(
        &mut self,
        step: CustomHostStep,
        value: String,
    ) -> anyhow::Result<Option<AwsSignIn>> {
        match step {
            CustomHostStep::ProxyUrl(setup) => self.choose_proxy_api(setup, value),
            CustomHostStep::Name { api } => self.submit_custom_provider_name(api, value),
            CustomHostStep::CustomUrl { name, api } => {
                self.submit_custom_provider_url(name, api, value)
            }
            CustomHostStep::BuiltinUrl { name } => self.submit_builtin_endpoint_url(name, value),
            CustomHostStep::BedrockProfile { target } => {
                self.submit_bedrock_profile(target, value);
                Ok(())
            }
            CustomHostStep::BedrockRegion { target, profile } => {
                return Ok(self.submit_bedrock_region(target, profile, value));
            }
        }
        .map(|()| None)
    }

    fn submit_custom_provider_name(
        &mut self,
        api: OpenAiCompatibleApi,
        value: String,
    ) -> anyhow::Result<()> {
        let name = value.trim().to_ascii_lowercase();
        if let Err(error) = provider::validate_custom_provider_name(&name) {
            return self.retry_custom_host_step(CustomHostStep::Name { api }, value, error);
        }
        self.edit_custom_host_step(
            CustomHostStep::CustomUrl { name, api },
            DEFAULT_BASE_URL.into(),
            "enter the custom provider URL",
        );
        Ok(())
    }

    fn submit_custom_provider_url(
        &mut self,
        name: String,
        api: OpenAiCompatibleApi,
        value: String,
    ) -> anyhow::Result<()> {
        let repository = &self.info.services.config_repository;
        match HostLogin::custom(repository, &name, value.trim(), api) {
            Ok(login) => self.ask_host_key(login),
            Err(error) => {
                let step = CustomHostStep::CustomUrl { name, api };
                return self.retry_custom_host_step(step, value, error);
            }
        }
        Ok(())
    }

    fn submit_builtin_endpoint_url(&mut self, name: String, value: String) -> anyhow::Result<()> {
        let repository = &self.info.services.config_repository;
        match HostLogin::builtin(repository, &name, value.trim()) {
            Ok(login) => self.ask_host_key(login),
            Err(error) => {
                let step = CustomHostStep::BuiltinUrl { name };
                return self.retry_custom_host_step(step, value, error);
            }
        }
        Ok(())
    }

    fn ask_host_key(&mut self, (host, target): (HostLogin, LoginTarget)) {
        self.input_ui
            .set_composer(ComposerMode::SecretInput(SecretInput::host(target, host)));
        self.set_status("enter API key or leave blank");
    }

    /// Saves the address `login` collected, if any. `false` when that
    /// failed, which ends the login.
    pub(super) fn save_login_host(&mut self, login: &KeyLogin) -> bool {
        let Some(host) = &login.host else {
            return true;
        };
        match host.save(&self.info.services.config_repository) {
            Ok(()) => true,
            Err(error) => {
                self.fail_sign_in(
                    "login failed",
                    format!("could not save {}: {error:#}", host.name()),
                );
                false
            }
        }
    }

    /// Takes back the address [`Self::save_login_host`] saved, for a login
    /// that failed for `reason`. Returns the reason to report.
    pub(super) fn undo_login_host(&self, login: &KeyLogin, reason: String) -> String {
        let Some(host) = &login.host else {
            return reason;
        };
        match host.undo(&self.info.services.config_repository) {
            Ok(()) => reason,
            Err(error) => format!("{reason}; could not remove {}: {error:#}", host.name()),
        }
    }

    pub(super) fn announce_login_host(&mut self, login: &KeyLogin) {
        if let Some(host) = &login.host {
            self.insert_entry(&Entry::Notice(saved_endpoint_notice(
                host.name(),
                &host.describe(),
            )));
        }
    }

    /// Reports the failure and reopens the same step with what the user typed.
    fn retry_custom_host_step(
        &mut self,
        step: CustomHostStep,
        value: String,
        error: anyhow::Error,
    ) -> anyhow::Result<()> {
        self.fail_sign_in("login failed", format!("{error:#}"));
        self.edit_custom_host_step(step, value, "login failed");
        Ok(())
    }

    pub(super) fn cancel_custom_host_step(&mut self) {
        // Same recovery as pending-login / API-key Esc.
        self.restore_after_cancelled_login();
    }
}

fn saved_endpoint_notice(name: &str, base_url: &str) -> String {
    match provider::provider_descriptor(name) {
        Some(descriptor) if descriptor.enabled_by_config_table() => {
            format!("saved {} {base_url}", descriptor.display_name)
        }
        Some(descriptor) if descriptor.collects_login_endpoint() => {
            format!("saved {} endpoint {base_url}", descriptor.display_name)
        }
        _ => format!("saved custom provider {name} at {base_url}"),
    }
}
