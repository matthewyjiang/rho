//! AWS request signing, region selection, and credentials from the AWS
//! CLI, for the Bedrock provider.
//!
//! Every value comes from an [`AwsEnvironment`] snapshot, read through the
//! caller's credential store, so a daemon session signs with its client's
//! AWS settings rather than the daemon's, and runs the AWS CLI with its
//! client's whole environment.

use std::fmt;

use crate::{credentials::CredentialStore, model::ModelError};

pub(crate) mod credentials;
pub(crate) mod sigv4;

pub(crate) use credentials::{AwsCliCredentials, AwsCredentials};

/// The environment of the party a request runs for: the region it names,
/// and the whole of it for the AWS CLI to run with.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct AwsEnvironment {
    /// `AWS_REGION`, then `AWS_DEFAULT_REGION`.
    region: Option<String>,
    /// The party's whole environment, which replaces this process's for the
    /// AWS CLI. `None` keeps this process's own, for a process that acts for
    /// one user.
    full: Option<Vec<(String, String)>>,
}

impl AwsEnvironment {
    /// The environment of whoever `store` belongs to: a daemon client's
    /// whole environment, or this process's.
    pub(crate) fn of_store(store: &dyn CredentialStore) -> Self {
        Self {
            region: Self::read_region(|name| store.environment_variable(name)),
            full: store.environment(),
        }
    }

    /// One that names `region`, if any, for tests.
    #[cfg(test)]
    pub(crate) fn in_region(region: Option<&str>) -> Self {
        Self {
            region: region.map(str::to_owned),
            full: None,
        }
    }

    fn read_region(lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
        ["AWS_REGION", "AWS_DEFAULT_REGION"]
            .into_iter()
            .filter_map(lookup)
            .map(|region| region.trim().to_owned())
            .find(|region| !region.is_empty())
    }

    pub(crate) fn region(&self) -> Option<&str> {
        self.region.as_deref()
    }

    /// The whole environment the AWS CLI runs with, when it is not this
    /// process's.
    pub(crate) fn full(&self) -> Option<&[(String, String)]> {
        self.full.as_deref()
    }
}

impl fmt::Debug for AwsEnvironment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The whole environment may hold any secret; only its size shows.
        formatter
            .debug_struct("AwsEnvironment")
            .field("region", &self.region)
            .field("variables", &self.full.as_ref().map(Vec::len))
            .finish()
    }
}

/// The region requests go to: `configured`, then `AWS_REGION`, then
/// `AWS_DEFAULT_REGION`.
pub(crate) fn resolve_region(
    configured: Option<&str>,
    env: &AwsEnvironment,
) -> Result<String, ModelError> {
    let region = configured.or_else(|| env.region()).ok_or_else(|| {
        ModelError::SignIn(
            "no AWS region for Bedrock; choose one when you sign in to AWS Bedrock, or set AWS_REGION"
                .into(),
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
        Err(ModelError::SignIn(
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
