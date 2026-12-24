//! AWS request signing, region selection, and credentials from the AWS
//! CLI, for the Bedrock provider.
//!
//! Every value comes from an [`AwsEnvironment`] snapshot, read through the
//! caller's credential store, so a daemon session signs with its client's
//! AWS settings rather than the daemon's, and runs the AWS CLI with its
//! client's whole environment.

use std::{collections::BTreeMap, fmt};

use crate::model::ModelError;

pub(crate) mod credentials;
pub(crate) mod sigv4;

pub(crate) use credentials::{AwsCliCredentials, AwsCredentials};

/// The variables Rho reads itself: the region and the profile the
/// environment selects. The AWS CLI gets the caller's whole environment.
const VARIABLES: &[&str] = &[
    "AWS_PROFILE",
    "AWS_DEFAULT_PROFILE",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "AWS_BEARER_TOKEN_BEDROCK",
];

/// Variables whose values are secrets and never appear in `Debug` output.
const SECRET_VARIABLES: &[&str] = &["AWS_BEARER_TOKEN_BEDROCK"];

/// A snapshot of the environment of the party a request runs for: the AWS
/// variables Rho reads, and the whole environment the AWS CLI runs with.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct AwsEnvironment {
    vars: BTreeMap<&'static str, String>,
    /// The party's whole environment, which replaces this process's for the
    /// AWS CLI. `None` keeps this process's own, for a process that acts for
    /// one user.
    full: Option<Vec<(String, String)>>,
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
        Self { vars, full: None }
    }

    /// The environment of whoever `store` belongs to: a daemon client's
    /// whole environment, or this process's.
    pub(crate) fn of_store(store: &dyn crate::credentials::CredentialStore) -> Self {
        Self {
            full: store.environment(),
            ..Self::read(|name| store.environment_variable(name))
        }
    }

    /// This snapshot with `full` as the whole environment the CLI runs with.
    #[cfg(test)]
    pub(crate) fn with_full(mut self, full: Option<Vec<(String, String)>>) -> Self {
        self.full = full;
        self
    }

    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }

    /// The whole environment the AWS CLI runs with, when it is not this
    /// process's.
    pub(crate) fn full(&self) -> Option<&[(String, String)]> {
        self.full.as_deref()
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
        // The whole environment may hold any secret; only its size shows.
        if let Some(full) = &self.full {
            map.entry(&"environment", &format_args!("{} variables", full.len()));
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
            ModelError::SignIn(
                "no AWS region for Bedrock; choose one with /login aws-bedrock or set AWS_REGION"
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
