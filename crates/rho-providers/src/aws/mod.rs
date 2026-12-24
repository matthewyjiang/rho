//! AWS request signing, region selection, and the standard credential chain,
//! for the Bedrock provider.
//!
//! Every value comes from an [`AwsEnvironment`] snapshot, read through the
//! caller's credential store, so a daemon session signs with its client's
//! AWS settings rather than the daemon's.

use std::{collections::BTreeMap, fmt, path::PathBuf};

use crate::model::ModelError;

pub(crate) mod credentials;
mod profile;
pub(crate) mod sigv4;
mod sources;

pub(crate) use credentials::{AwsCredentials, CredentialChain};
pub(crate) use profile::ProfileFiles;

/// The AWS variables Rho reads, in the order the chain consults them.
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
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE",
    "AWS_EC2_METADATA_DISABLED",
    "AWS_EC2_METADATA_SERVICE_ENDPOINT",
    "AWS_BEARER_TOKEN_BEDROCK",
    "HOME",
    "USERPROFILE",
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

    /// The profile `AWS_PROFILE` (or `AWS_DEFAULT_PROFILE`) names, and
    /// whether one was named at all.
    pub(crate) fn profile(&self) -> (&str, ProfileChoice) {
        match self
            .get("AWS_PROFILE")
            .or_else(|| self.get("AWS_DEFAULT_PROFILE"))
        {
            Some(name) => (name, ProfileChoice::Named),
            None => ("default", ProfileChoice::Default),
        }
    }

    fn home(&self) -> Option<PathBuf> {
        self.get("HOME")
            .or_else(|| self.get("USERPROFILE"))
            .map(PathBuf::from)
    }

    /// A configured file path with a leading `~/` expanded, or `fallback`
    /// under the home directory's `.aws`.
    fn aws_file(&self, variable: &str, fallback: &str) -> Option<PathBuf> {
        match self.get(variable) {
            Some(path) => match path.strip_prefix("~/") {
                Some(rest) => self.home().map(|home| home.join(rest)),
                None => Some(PathBuf::from(path)),
            },
            None => self.home().map(|home| home.join(".aws").join(fallback)),
        }
    }

    pub(crate) fn config_file(&self) -> Option<PathBuf> {
        self.aws_file("AWS_CONFIG_FILE", "config")
    }

    pub(crate) fn credentials_file(&self) -> Option<PathBuf> {
        self.aws_file("AWS_SHARED_CREDENTIALS_FILE", "credentials")
    }

    pub(crate) fn sso_cache_dir(&self) -> Option<PathBuf> {
        self.home()
            .map(|home| home.join(".aws").join("sso").join("cache"))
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

/// Whether the profile was named by the environment or is the implicit
/// `default`. A named profile that does not exist is an error; a missing
/// `default` lets the chain go on to container and instance credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProfileChoice {
    Named,
    Default,
}

/// The region requests go to: `configured`, then `AWS_REGION`, then
/// `AWS_DEFAULT_REGION`, then the selected profile's `region`.
pub(crate) fn resolve_region(
    configured: Option<&str>,
    env: &AwsEnvironment,
    files: &ProfileFiles,
) -> Result<String, ModelError> {
    let region = configured
        .map(str::to_owned)
        .or_else(|| env.get("AWS_REGION").map(str::to_owned))
        .or_else(|| env.get("AWS_DEFAULT_REGION").map(str::to_owned))
        .or_else(|| {
            files
                .profile(env.profile().0)
                .and_then(|profile| profile.get("region").map(str::to_owned))
        })
        .ok_or_else(|| {
            ModelError::Credentials(
                "no AWS region; set region under [providers.aws-bedrock], AWS_REGION, or the profile's region".into(),
            )
        })?;
    validate_region(&region)?;
    Ok(region)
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
