//! Signs in to an account with a device code (RFC 8628).
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::{
    header::{HeaderValue, ACCEPT, AUTHORIZATION},
    StatusCode,
};
use rho_script::{language::Key, Call};
use serde::Deserialize;
use serde_json::Value;
use tokio::time::sleep;

use crate::{credentials::AccountTokens, model::TransportError};

use super::{
    account_token::{AccountSignIn, KeyTrade},
    device_code::{
        poll_device_token, standard_device_poll_step, DeviceCodeResponse, DevicePollOutcome,
        DevicePollRequest, DevicePollStep,
    },
};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REFRESH_ATTEMPTS: u32 = 3;

#[derive(Clone)]
pub(super) struct DeviceLogin {
    pub(super) user_code: String,
    pub(super) verification_uri: String,
    pub(super) verification_uri_complete: Option<String>,
    device_code: String,
    expires_in: Duration,
    interval: Duration,
}

impl std::fmt::Debug for DeviceLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceLogin")
            .field("user_code", &"[REDACTED]")
            .field("verification_uri", &self.verification_uri)
            .field("verification_uri_complete", &"[REDACTED]")
            .field("device_code", &"[REDACTED]")
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish()
    }
}

/// Says what went wrong, to go after the account's name.
#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("OAuth request failed: {0}")]
    Request(#[source] TransportError),
    #[error("OAuth credentials were rejected: {0}")]
    Unauthorized(String),
    #[error("device login failed: {0}")]
    Device(String),
    #[error("device login timed out")]
    Timeout,
    #[error("gives out no more API keys for now")]
    RateLimited,
    #[error("gave no API key{0}")]
    NoKey(String),
    #[error("OAuth token response was missing or invalid: {0}")]
    InvalidToken(&'static str),
}

impl From<reqwest::Error> for AccountError {
    fn from(error: reqwest::Error) -> Self {
        Self::Request(TransportError::from_reqwest(error))
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    scope: Option<String>,
    token_type: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

pub(super) async fn start(sign_in: &AccountSignIn) -> Result<DeviceLogin, AccountError> {
    start_with(&client()?, sign_in).await
}

pub(super) async fn complete(
    sign_in: &AccountSignIn,
    login: DeviceLogin,
) -> Result<AccountTokens, AccountError> {
    complete_with(&client()?, sign_in, login).await
}

/// Trades `refresh_token` for new tokens, and saves nothing.
pub(super) async fn renew(
    client: &reqwest::Client,
    sign_in: &AccountSignIn,
    refresh_token: &str,
) -> Result<AccountTokens, AccountError> {
    tokio::time::timeout(super::RENEWAL_TIMEOUT, async {
        match sign_in.key {
            Some(key) => exchange_key(client, key, refresh_token).await,
            None => request_renewal(client, sign_in, refresh_token).await,
        }
    })
    .await
    .map_err(|_| AccountError::Timeout)?
}

async fn request_renewal(
    client: &reqwest::Client,
    sign_in: &AccountSignIn,
    refresh_token: &str,
) -> Result<AccountTokens, AccountError> {
    for attempt in 0..MAX_REFRESH_ATTEMPTS {
        let response = client
            .post(sign_in.token_url)
            .header(ACCEPT, "application/json")
            .form(&[
                ("client_id", sign_in.client_id),
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
            ])
            .send()
            .await;
        match response {
            Ok(response)
                if refresh_status_is_retryable(response.status())
                    && attempt + 1 < MAX_REFRESH_ATTEMPTS =>
            {
                sleep(refresh_backoff(attempt)).await;
            }
            Ok(response) => return parse_token(response).await,
            Err(_) if attempt + 1 < MAX_REFRESH_ATTEMPTS => {
                sleep(refresh_backoff(attempt)).await;
            }
            Err(error) => return Err(AccountError::from(error)),
        }
    }
    unreachable!("refresh loop always returns on its final attempt")
}

/// Trades the account's token for an API key, and keeps the token to do it
/// again.
async fn exchange_key(
    client: &reqwest::Client,
    KeyTrade { key, read }: KeyTrade,
    account_token: &str,
) -> Result<AccountTokens, AccountError> {
    let mut headers = crate::provider::fixed_headers(&key.headers, Some(account_token))
        .map_err(|_| AccountError::Unauthorized("the saved token is damaged".into()))?;
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    let request = match &key.body {
        Some(body) => client.post(&key.url).json(body),
        None => client.get(&key.url),
    };
    let request = if headers.contains_key(AUTHORIZATION) {
        request
    } else {
        request.bearer_auth(account_token)
    };
    let response = request.headers(headers).send().await?;
    let status = response.status();
    let body: Value = serde_json::from_slice(&response.bytes().await?).unwrap_or_default();
    // The code only: the answer's other words could hold the key.
    let code = body["error"]
        .as_str()
        .filter(|code| code.len() <= 64 && !code.contains(char::is_whitespace))
        .map_or_else(|| format!("HTTP {status}"), str::to_owned);
    match status {
        StatusCode::TOO_MANY_REQUESTS => return Err(AccountError::RateLimited),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            return Err(AccountError::Unauthorized(code))
        }
        _ if !status.is_success() => return Err(AccountError::NoKey(format!(": {code}"))),
        _ => {}
    }
    // Where Meta sends someone who has to set up or pay for the plan first.
    let setup = ["action_url", "require_payment_action_url"]
        .iter()
        .find_map(|field| body[*field].as_str().filter(|url| !url.is_empty()))
        .map(|url| format!(". Complete setup at {url}."));
    let found: Option<Call<Key>> = read
        .read(body)
        .await
        // The error can quote the answer, and so the key.
        .map_err(|_| AccountError::NoKey(" that Rho can read".into()))?;
    let Call(found) = found.ok_or_else(|| AccountError::NoKey(setup.unwrap_or_default()))?;
    let expires_at = found
        .expires_at
        .or_else(|| Some(now_unix() + found.expires_in?))
        .ok_or(AccountError::InvalidToken("expires_at or expires_in"))?;
    Ok(AccountTokens {
        access_token: required(Some(found.token), "token")?,
        refresh_token: Some(account_token.into()),
        expires_at_unix: Some(expires_at),
        scope: String::new(),
        token_type: "Bearer".into(),
        expires_in: None,
        api_base: found.url,
    })
}

fn refresh_status_is_retryable(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

fn refresh_backoff(attempt: u32) -> Duration {
    Duration::from_secs(1_u64 << attempt)
}

fn client() -> Result<reqwest::Client, AccountError> {
    Ok(crate::reqwest_client_builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent(crate::rho_user_agent())
        .build()?)
}

async fn start_with(
    client: &reqwest::Client,
    sign_in: &AccountSignIn,
) -> Result<DeviceLogin, AccountError> {
    let response = client
        .post(sign_in.device_url)
        .header(ACCEPT, "application/json")
        .form(&[
            ("client_id", Some(sign_in.client_id)),
            ("scope", sign_in.scope),
        ])
        .send()
        .await?;
    let status = response.status();
    let body: DeviceCodeResponse = response.json().await?;
    if !status.is_success() {
        return Err(AccountError::Device(oauth_error(
            body.error,
            body.error_description,
        )));
    }
    let filled = |uri: &String| !uri.is_empty();
    let verification_uri_complete = body.verification_uri_complete.filter(filled);
    let verification_uri = body.verification_uri.filter(filled);
    Ok(DeviceLogin {
        device_code: required(body.device_code, "device_code")?,
        user_code: required(body.user_code, "user_code")?,
        verification_uri: required(
            verification_uri.or_else(|| verification_uri_complete.clone()),
            "verification_uri",
        )?,
        verification_uri_complete,
        expires_in: Duration::from_secs(body.expires_in.unwrap_or(15 * 60)),
        interval: Duration::from_secs(body.interval.unwrap_or(5).max(1)),
    })
}

async fn complete_with(
    client: &reqwest::Client,
    sign_in: &AccountSignIn,
    login: DeviceLogin,
) -> Result<AccountTokens, AccountError> {
    let form = [
        ("client_id", sign_in.client_id),
        ("device_code", login.device_code.as_str()),
        ("grant_type", DEVICE_GRANT),
    ];
    let extra_headers = [("accept", "application/json")];
    match poll_device_token(
        DevicePollRequest {
            client,
            endpoint: sign_in.token_url,
            form: &form,
            extra_headers: &extra_headers,
            expires_in: login.expires_in,
            interval: login.interval,
        },
        |status, body: TokenResponse| {
            // GitHub says "authorization_pending" with a 200.
            if let Some(step) = standard_device_poll_step(body.error.as_deref()) {
                return step;
            }
            if status.is_success() && body.error.is_none() {
                return DevicePollStep::Tokens(body);
            }
            DevicePollStep::Fatal {
                error: oauth_error(body.error, body.error_description),
            }
        },
    )
    .await?
    {
        DevicePollOutcome::Tokens(body) => match sign_in.key {
            Some(key) => {
                let token = required(body.access_token, "access_token")?;
                exchange_key(client, key, &token).await
            }
            None => tokens_from_body(StatusCode::OK, body),
        },
        DevicePollOutcome::Denied { description } => Err(AccountError::Device(description)),
        DevicePollOutcome::Timeout => Err(AccountError::Timeout),
        DevicePollOutcome::Fatal { error } => Err(AccountError::Device(error)),
    }
}

async fn parse_token(response: reqwest::Response) -> Result<AccountTokens, AccountError> {
    let status = response.status();
    let body: TokenResponse = response.json().await?;
    tokens_from_body(status, body)
}

fn tokens_from_body(
    status: StatusCode,
    body: TokenResponse,
) -> Result<AccountTokens, AccountError> {
    if status == StatusCode::UNAUTHORIZED
        || status == StatusCode::FORBIDDEN
        || body.error.as_deref() == Some("invalid_grant")
    {
        return Err(AccountError::Unauthorized(oauth_error(
            body.error,
            body.error_description,
        )));
    }
    if !status.is_success() {
        return Err(AccountError::Device(oauth_error(
            body.error,
            body.error_description,
        )));
    }
    let expires_in = body
        .expires_in
        .filter(|value| *value > 0)
        .ok_or(AccountError::InvalidToken("expires_in"))?;
    Ok(AccountTokens {
        access_token: required(body.access_token, "access_token")?,
        refresh_token: Some(required(body.refresh_token, "refresh_token")?),
        expires_at_unix: Some(now_unix() + expires_in as i64),
        scope: body.scope.unwrap_or_default(),
        token_type: body.token_type.unwrap_or_else(|| "Bearer".into()),
        expires_in: Some(expires_in),
        api_base: None,
    })
}

fn required(value: Option<String>, field: &'static str) -> Result<String, AccountError> {
    value
        .filter(|value| !value.is_empty())
        .ok_or(AccountError::InvalidToken(field))
}

fn oauth_error(error: Option<String>, description: Option<String>) -> String {
    description
        .or(error)
        .unwrap_or_else(|| "unknown error".into())
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
#[path = "account_login_tests.rs"]
mod tests;
