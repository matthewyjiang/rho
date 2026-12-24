//! `[providers.aws-bedrock]`, which turns the Bedrock provider on.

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
    pub(super) fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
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
pub(super) struct PartialBedrockConfig {
    region: Option<String>,
    profile: Option<String>,
}

#[derive(Serialize)]
pub(super) struct PersistedBedrockConfig<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<&'a str>,
}

impl ProviderConfigs {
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
    /// [`Self::resolved_provider_endpoint`]), with the AWS profile for Bedrock.
    pub(crate) fn provider_model_endpoint<'a>(
        &'a self,
        provider: &str,
        endpoint: Option<&'a Url>,
    ) -> rho_providers::model::provider_models::ProviderModelEndpoint<'a> {
        use rho_providers::model::provider_models::ProviderModelEndpoint;
        if provider == BedrockConfig::NAME {
            return ProviderModelEndpoint::Bedrock {
                runtime: endpoint,
                profile: self.providers.aws_profile(provider),
            };
        }
        endpoint.map_or(
            ProviderModelEndpoint::ProviderOwned,
            ProviderModelEndpoint::OpenAiCompatible,
        )
    }
}
