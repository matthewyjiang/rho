//! `[providers.aws-bedrock]`, which turns the Bedrock provider on.
//!
//! `/login aws-bedrock` writes it, as Ollama's login writes its endpoint:
//! the AWS profile and region of an AWS login, or the region of a Bedrock
//! API key, which is saved in the credential store. `/logout` removes it.

use serde::{Deserialize, Serialize};
use url::Url;

use super::{Config, ConfigError, ProviderConfigs};

/// Bedrock settings. AWS credentials are never stored here: requests sign
/// with what `aws configure export-credentials` prints for whoever runs the
/// session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BedrockConfig {
    /// Region and its runtime endpoint. `None` uses `AWS_REGION`,
    /// or `AWS_DEFAULT_REGION`.
    region: Option<(String, Url)>,
    /// The AWS CLI profile to export credentials for. `None` lets
    /// `AWS_PROFILE` choose.
    profile: Option<String>,
}

impl BedrockConfig {
    pub(super) const NAME: &'static str = "aws-bedrock";

    pub(super) fn resolve(partial: PartialBedrockConfig) -> Result<Self, ConfigError> {
        let region = partial
            .region
            .map(|region| {
                let region = region.trim().to_owned();
                rho_providers::providers::bedrock_runtime_url(&region)
                    .map(|endpoint| (region, endpoint))
                    .map_err(|_| {
                        ConfigError::at(
                            "providers.aws-bedrock.region",
                            "must be an AWS region such as us-east-1",
                        )
                    })
            })
            .transpose()?;
        let profile = partial
            .profile
            .map(|profile| {
                let profile = profile.trim().to_owned();
                // The name becomes a CLI argument; one that looks like a flag
                // would change the command.
                if profile.is_empty() || profile.starts_with('-') {
                    Err(ConfigError::at(
                        "providers.aws-bedrock.profile",
                        "must be the name of an AWS CLI profile",
                    ))
                } else {
                    Ok(profile)
                }
            })
            .transpose()?;
        Ok(Self { region, profile })
    }

    /// The runtime endpoint of the configured region.
    pub(super) fn endpoint(&self) -> Option<&Url> {
        self.region.as_ref().map(|(_, endpoint)| endpoint)
    }

    /// The AWS CLI profile requests sign as, when the table names one.
    pub(crate) fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }

    /// The region requests go to, when the table names one.
    pub(crate) fn region(&self) -> Option<&str> {
        self.region.as_ref().map(|(region, _)| region.as_str())
    }

    pub(super) fn persisted(&self) -> PersistedBedrockConfig<'_> {
        PersistedBedrockConfig {
            region: self.region.as_ref().map(|(region, _)| region.as_str()),
            profile: self.profile.as_deref(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PartialBedrockConfig {
    region: Option<String>,
    profile: Option<String>,
}

impl PartialBedrockConfig {
    /// The settings a form or a sign-in was given. A refusal calls the setting
    /// what the form does, `region` or `profile`, not by its key in a file the
    /// person may never have opened.
    pub(crate) fn resolve_form(self) -> Result<BedrockConfig, String> {
        BedrockConfig::resolve(self).map_err(|ConfigError { key, message }| {
            let key = key.unwrap_or_default();
            let setting = key.rsplit('.').next().unwrap_or_default();
            format!("{setting} {message}")
        })
    }
}

#[derive(Serialize)]
pub(super) struct PersistedBedrockConfig<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<&'a str>,
}

impl ProviderConfigs {
    /// Takes `descriptor`'s login record from `on_disk`, the config file as
    /// it is now, so a long-lived process builds against the login made or
    /// removed since it loaded config. Other settings stay as they were.
    pub(crate) fn adopt_login(
        &mut self,
        on_disk: Self,
        descriptor: rho_providers::provider::ProviderDescriptor,
    ) {
        if descriptor.enabled_by_config_table() {
            self.aws_bedrock = on_disk.aws_bedrock;
        } else if descriptor.collects_login_endpoint() {
            self.ollama = on_disk.ollama;
        }
    }

    /// Records an AWS login: Bedrock signs as `profile` (the one the
    /// environment selects when `None`) in `region`. Refuses a profile or
    /// region that cannot be one, as loading the table would.
    pub(crate) fn set_bedrock_aws_login(
        &mut self,
        profile: Option<&str>,
        region: &str,
    ) -> Result<(), ConfigError> {
        let given = PartialBedrockConfig {
            region: Some(region.to_owned()),
            profile: profile.map(str::to_owned),
        };
        self.aws_bedrock = Some(given.resolve_form().map_err(ConfigError::unkeyed)?);
        Ok(())
    }

    /// Records the region a Bedrock API key's requests go to, keeping any
    /// profile an AWS login recorded.
    pub(crate) fn set_bedrock_region(&mut self, region: &str) -> Result<(), ConfigError> {
        let profile = self
            .aws_bedrock
            .as_ref()
            .and_then(|bedrock| bedrock.profile.clone());
        self.set_bedrock_aws_login(profile.as_deref(), region)
    }

    /// The region and profile `[providers.aws-bedrock]` records, when it
    /// exists.
    pub(crate) fn bedrock_login(&self) -> Option<(Option<&str>, Option<&str>)> {
        self.aws_bedrock.as_ref().map(|bedrock| {
            (
                bedrock.region.as_ref().map(|(region, _)| region.as_str()),
                bedrock.profile(),
            )
        })
    }

    /// The AWS region `provider` sends requests to, when it is Bedrock and
    /// its table names one.
    pub(crate) fn aws_region(&self, provider: &str) -> Option<&str> {
        (provider == BedrockConfig::NAME)
            .then(|| self.aws_bedrock.as_ref()?.region())
            .flatten()
    }

    /// The AWS CLI profile `provider` signs as, when it is Bedrock and its
    /// table names one.
    pub(crate) fn aws_profile(&self, provider: &str) -> Option<&str> {
        (provider == BedrockConfig::NAME)
            .then(|| self.aws_bedrock.as_ref()?.profile())
            .flatten()
    }
}

impl Config {
    /// Where model discovery for `provider` goes: `endpoint` (from
    /// [`Self::resolved_provider_endpoint`]), or for Bedrock its region and
    /// AWS profile.
    pub(crate) fn provider_model_endpoint<'a>(
        &'a self,
        provider: &str,
        endpoint: Option<&'a Url>,
    ) -> rho_providers::model::provider_models::ProviderModelEndpoint<'a> {
        use rho_providers::model::provider_models::ProviderModelEndpoint;
        if provider == BedrockConfig::NAME {
            return ProviderModelEndpoint::Bedrock {
                region: self.providers.aws_region(provider),
                profile: self.providers.aws_profile(provider),
            };
        }
        endpoint.map_or(
            ProviderModelEndpoint::ProviderOwned,
            ProviderModelEndpoint::OpenAiCompatible,
        )
    }
}
