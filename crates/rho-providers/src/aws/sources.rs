//! Credential sources that run a command or make a request: SSO,
//! `credential_process`, container credentials, and instance metadata.

use std::{
    net::Ipv6Addr,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Deserialize;

use super::{credentials::SsoProfile, AwsCredentials, AwsEnvironment};
use crate::model::ModelError;

const PROCESS_TIMEOUT: Duration = Duration::from_secs(60);
const METADATA_TIMEOUT: Duration = Duration::from_secs(2);
const SOURCE_TIMEOUT: Duration = Duration::from_secs(10);
const CONTAINER_HOST: &str = "http://169.254.170.2";
const INSTANCE_METADATA_ENDPOINT: &str = "http://169.254.169.254";

fn credential_error(message: impl Into<String>) -> ModelError {
    ModelError::Credentials(message.into())
}

fn parse_expiration(value: Option<&str>) -> Option<SystemTime> {
    let parsed = chrono::DateTime::parse_from_rfc3339(value?).ok()?;
    Some(SystemTime::from(parsed))
}

/// `credential_process` output (version 1).
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProcessOutput {
    version: u32,
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
    expiration: Option<String>,
}

/// Runs `command` (split on whitespace, with `"` and `'` quoting) and reads
/// its JSON credentials. The command does not run through a shell.
pub(super) async fn process(command: &str) -> Result<AwsCredentials, ModelError> {
    let words = split_command(command)
        .filter(|words| !words.is_empty())
        .ok_or_else(|| credential_error("AWS credential_process is empty or badly quoted"))?;
    let output = tokio::time::timeout(
        PROCESS_TIMEOUT,
        tokio::process::Command::new(&words[0])
            .args(&words[1..])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| credential_error("AWS credential_process did not finish within 60 seconds"))?
    .map_err(|error| credential_error(format!("could not run AWS credential_process: {error}")))?;
    if !output.status.success() {
        return Err(credential_error(format!(
            "AWS credential_process exited with {}",
            output.status
        )));
    }
    parse_process_output(&output.stdout)
}

pub(super) fn parse_process_output(stdout: &[u8]) -> Result<AwsCredentials, ModelError> {
    let output: ProcessOutput = serde_json::from_slice(stdout).map_err(|_| {
        credential_error("AWS credential_process did not print version 1 credentials JSON")
    })?;
    if output.version != 1 {
        return Err(credential_error(format!(
            "AWS credential_process printed version {}; only version 1 is supported",
            output.version
        )));
    }
    Ok(AwsCredentials::new(
        output.access_key_id,
        output.secret_access_key,
        output.session_token,
        parse_expiration(output.expiration.as_deref()),
    ))
}

/// Splits a command line into words. `None` when a quote is left open.
pub(super) fn split_command(command: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote = None;
    for ch in command.chars() {
        match (quote, ch) {
            (Some(open), ch) if ch == open => quote = None,
            (Some(_), ch) => word.push(ch),
            (None, '"' | '\'') => {
                quote = Some(ch);
                in_word = true;
            }
            (None, ch) if ch.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            (None, ch) => {
                word.push(ch);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

/// One `aws sso login` token cache file.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SsoToken {
    start_url: Option<String>,
    access_token: Option<String>,
    expires_at: Option<String>,
}

/// The cached SSO access token for `start_url`, if one is still valid.
pub(super) fn cached_sso_token(
    cache_dir: &Path,
    start_url: &str,
    now: SystemTime,
) -> Option<String> {
    let entries = std::fs::read_dir(cache_dir).ok()?;
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<SsoToken>(&bytes).ok())
        .filter(|token| token.start_url.as_deref() == Some(start_url))
        .filter(|token| parse_expiration(token.expires_at.as_deref()).is_some_and(|at| at > now))
        .find_map(|token| token.access_token)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SsoRoleCredentials {
    role_credentials: SsoCredentials,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SsoCredentials {
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
    /// Milliseconds since the Unix epoch.
    expiration: Option<u64>,
}

pub(super) async fn sso(
    client: &reqwest::Client,
    env: &AwsEnvironment,
    profile: &str,
    sso: &SsoProfile,
) -> Result<AwsCredentials, ModelError> {
    super::validate_region(&sso.region)?;
    let token = env
        .sso_cache_dir()
        .and_then(|dir| cached_sso_token(&dir, &sso.start_url, SystemTime::now()))
        .ok_or_else(|| {
            credential_error(format!(
                "the AWS SSO session for profile '{profile}' is missing or expired; run `aws sso login --profile {profile}`"
            ))
        })?;
    let mut url = url::Url::parse(&super::regional_endpoint("portal.sso", &sso.region))
        .map_err(|error| credential_error(format!("invalid AWS SSO endpoint: {error}")))?;
    url.set_path("/federation/credentials");
    url.query_pairs_mut()
        .append_pair("role_name", &sso.role_name)
        .append_pair("account_id", &sso.account_id);
    let response = client
        .get(url)
        .header("x-amz-sso_bearer_token", token)
        .timeout(SOURCE_TIMEOUT)
        .send()
        .await?;
    let response = crate::provider_backend::http_error::error_for_status(response).await?;
    let SsoRoleCredentials {
        role_credentials: credentials,
    } = response.json().await?;
    Ok(AwsCredentials::new(
        credentials.access_key_id,
        credentials.secret_access_key,
        credentials.session_token,
        credentials
            .expiration
            .map(|millis| UNIX_EPOCH + Duration::from_millis(millis)),
    ))
}

/// Container and instance metadata credential JSON.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MetadataCredentials {
    access_key_id: String,
    secret_access_key: String,
    token: Option<String>,
    expiration: Option<String>,
}

impl From<MetadataCredentials> for AwsCredentials {
    fn from(credentials: MetadataCredentials) -> Self {
        AwsCredentials::new(
            credentials.access_key_id,
            credentials.secret_access_key,
            credentials.token,
            parse_expiration(credentials.expiration.as_deref()),
        )
    }
}

/// The container credentials endpoint the environment names, if any.
/// A full URI must be HTTPS, or HTTP to a loopback or the container
/// metadata addresses, so credentials are never fetched from a remote host
/// in the clear.
pub(super) fn container_endpoint(env: &AwsEnvironment) -> Result<Option<url::Url>, ModelError> {
    let raw = match (
        env.get("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI"),
        env.get("AWS_CONTAINER_CREDENTIALS_FULL_URI"),
    ) {
        (Some(relative), _) => format!("{CONTAINER_HOST}{relative}"),
        (None, Some(full)) => full.to_owned(),
        (None, None) => return Ok(None),
    };
    let url = url::Url::parse(&raw)
        .map_err(|_| credential_error("AWS container credentials URI is not a URL"))?;
    let allowed = match url.scheme() {
        "https" => true,
        "http" => match url.host() {
            Some(url::Host::Ipv4(ip)) => {
                ip.is_loopback() || [[169, 254, 170, 2], [169, 254, 170, 23]].contains(&ip.octets())
            }
            Some(url::Host::Ipv6(ip)) => {
                ip.is_loopback() || ip == Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x23)
            }
            Some(url::Host::Domain(domain)) => domain == "localhost",
            None => false,
        },
        _ => false,
    };
    if !allowed {
        return Err(credential_error(
            "AWS container credentials URI must be HTTPS or a loopback or container metadata address",
        ));
    }
    Ok(Some(url))
}

pub(super) async fn container(
    client: &reqwest::Client,
    env: &AwsEnvironment,
) -> Result<Option<AwsCredentials>, ModelError> {
    let Some(url) = container_endpoint(env)? else {
        return Ok(None);
    };
    let token = match (
        env.get("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE"),
        env.get("AWS_CONTAINER_AUTHORIZATION_TOKEN"),
    ) {
        (Some(path), _) => Some(
            std::fs::read_to_string(path)
                .map_err(|_| {
                    credential_error("could not read AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE")
                })?
                .trim()
                .to_owned(),
        ),
        (None, token) => token.map(str::to_owned),
    };
    let mut request = client.get(url).timeout(SOURCE_TIMEOUT);
    if let Some(token) = token {
        request = request.header(reqwest::header::AUTHORIZATION, token);
    }
    let response =
        crate::provider_backend::http_error::error_for_status(request.send().await?).await?;
    let credentials: MetadataCredentials = response.json().await?;
    Ok(Some(credentials.into()))
}

/// IMDSv2 credentials of the instance role. `None` when the service does
/// not answer, as off EC2.
pub(super) async fn instance_metadata(
    client: &reqwest::Client,
    env: &AwsEnvironment,
) -> Option<AwsCredentials> {
    let base = env
        .get("AWS_EC2_METADATA_SERVICE_ENDPOINT")
        .unwrap_or(INSTANCE_METADATA_ENDPOINT)
        .trim_end_matches('/')
        .to_owned();
    let token = client
        .put(format!("{base}/latest/api/token"))
        .header("x-aws-ec2-metadata-token-ttl-seconds", "21600")
        .timeout(METADATA_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .text()
        .await
        .ok()?;
    let get = |path: String| {
        client
            .get(format!("{base}{path}"))
            .header("x-aws-ec2-metadata-token", token.as_str())
            .timeout(METADATA_TIMEOUT)
            .send()
    };
    let roles = get("/latest/meta-data/iam/security-credentials/".into())
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .text()
        .await
        .ok()?;
    let role = roles.lines().map(str::trim).find(|line| !line.is_empty())?;
    let credentials: MetadataCredentials =
        get(format!("/latest/meta-data/iam/security-credentials/{role}"))
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
    Some(credentials.into())
}

#[cfg(test)]
#[path = "sources_tests.rs"]
mod tests;
