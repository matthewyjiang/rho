//! `[providers.aws-bedrock]`, which turns the Bedrock provider on.

use serde::{Deserialize, Serialize};
use url::Url;

use super::ConfigError;

/// Bedrock settings. AWS credentials are never stored here: requests sign
/// with the AWS credential chain of whoever runs the session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BedrockConfig {
    /// Region and its runtime endpoint. `None` uses `AWS_REGION`,
    /// `AWS_DEFAULT_REGION`, or the AWS profile's region.
    region: Option<(String, Url)>,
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
        Ok(Self { region })
    }

    /// The runtime endpoint of the configured region.
    pub(super) fn endpoint(&self) -> Option<&Url> {
        self.region.as_ref().map(|(_, endpoint)| endpoint)
    }

    pub(super) fn persisted(&self) -> PersistedBedrockConfig<'_> {
        PersistedBedrockConfig {
            region: self.region.as_ref().map(|(region, _)| region.as_str()),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PartialBedrockConfig {
    region: Option<String>,
}

#[derive(Serialize)]
pub(super) struct PersistedBedrockConfig<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<&'a str>,
}
