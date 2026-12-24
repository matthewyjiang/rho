//! AWS request signing, region selection, and credentials from the AWS
//! CLI, for the Bedrock provider.
//!
//! Every value comes from an [`AwsEnvironment`] snapshot, read through the
//! caller's credential store, so a daemon session signs with its client's
//! AWS settings rather than the daemon's.

use std::{collections::BTreeMap, fmt};

use crate::model::ModelError;

pub(crate) mod credentials;
pub(crate) mod sigv4;

pub(crate) use credentials::{AwsCliCredentials, AwsCredentials};

/// The variables Rho reads and hands to the AWS CLI, which resolves
/// credentials from them: the profile, its files, keys in the environment,
/// and the settings of container, web identity, and instance credentials.
/// `PATH` and the home directory locate the CLI and `~/.aws`.
const VARIABLES: &[&str] = &[
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_PROFILE",
    "AWS_DEFAULT_PROFILE",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "AWS_CONFIG_FILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_CA_BUNDLE",
    "AWS_ROLE_ARN",
    "AWS_ROLE_SESSION_NAME",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE",
    "AWS_EC2_METADATA_DISABLED",
    "AWS_EC2_METADATA_SERVICE_ENDPOINT",
    "AWS_BEARER_TOKEN_BEDROCK",
    "HOME",
    "USERPROFILE",
    "PATH",
];

/// Variables whose values are secrets and never appear in `Debug` output.
const SECRET_VARIABLES: &[&str] = &[
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN",
    "AWS_BEARER_TOKEN_BEDROCK",
];

/// A snapshot of the AWS variables of the party a request runs for.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct AwsEnvironment {
    vars: BTreeMap<&'static str, String>,
}

impl AwsEnvironment {
    /// Reads each AWS variable through `lookup`, keeping the non-empty ones.
    pub(crate) fn read(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let vars = VARIABLES
            .iter()
            .filter_map(|name| {
                let value = lookup(name)?;
                (!value.trim().is_empty()).then(|| (*name, value.trim().to_owned()))
            })
            .collect();
        Self { vars }
    }

    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }

    /// Each variable Rho reads, with its value in this snapshot or `None`
    /// when the snapshot does not set it.
    pub(crate) fn variables(&self) -> impl Iterator<Item = (&'static str, Option<&str>)> + '_ {
        VARIABLES.iter().map(|name| (*name, self.get(name)))
    }
}

impl fmt::Debug for AwsEnvironment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = formatter.debug_map();
        for (name, value) in &self.vars {
            if SECRET_VARIABLES.contains(name) {
                map.entry(name, &"[REDACTED]");
            } else {
                map.entry(name, value);
            }
        }
        map.finish()
    }
}

/// The region requests go to: `configured`, then `AWS_REGION`, then
/// `AWS_DEFAULT_REGION`.
pub(crate) fn resolve_region(
    configured: Option<&str>,
    env: &AwsEnvironment,
) -> Result<String, ModelError> {
    let region = configured
        .or_else(|| env.get("AWS_REGION"))
        .or_else(|| env.get("AWS_DEFAULT_REGION"))
        .ok_or_else(|| {
            ModelError::Credentials(
                "no AWS region; set region under [providers.aws-bedrock] or AWS_REGION".into(),
            )
        })?;
    validate_region(region)?;
    Ok(region.to_owned())
}

/// A region is used in a host name, so it may only hold lowercase letters,
/// digits, and dashes.
pub(crate) fn validate_region(region: &str) -> Result<(), ModelError> {
    let valid = !region.is_empty()
        && region
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if valid {
        Ok(())
    } else {
        Err(ModelError::Credentials(
            "AWS region must contain only lowercase letters, digits, and dashes".into(),
        ))
    }
}

/// The DNS suffix of `region`'s partition.
pub(crate) fn dns_suffix(region: &str) -> &'static str {
    if region.starts_with("cn-") {
        "amazonaws.com.cn"
    } else {
        "amazonaws.com"
    }
}

/// `https://{service}.{region}.{suffix}` for a regional AWS endpoint.
pub(crate) fn regional_endpoint(service: &str, region: &str) -> String {
    format!("https://{service}.{region}.{}", dns_suffix(region))
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
