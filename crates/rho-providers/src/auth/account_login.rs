//! Signs in to an account with a device code (RFC 8628).
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::{
    header::{ACCEPT, CONTENT_TYPE},
    StatusCode,
};
use rho_script::language::AccountKey;
use serde::Deserialize;
use tokio::time::sleep;

use crate::{credentials::AccountTokens, model::TransportError};

use super::{
    account_token::AccountSignIn,
    device_code::{
        poll_device_token, standard_device_poll_step, DeviceCodeResponse, DevicePollHttp,
        DevicePollOutcome, DevicePollRequest, DevicePollStep, FirstPoll,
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

#[derive(Default, Deserialize)]
struct KeyResponse {
    api_key: Option<String>,
    /// Where Meta sends someone who has to set up or pay for the plan first.
    action_url: Option<String>,
    require_payment_action_url: Option<String>,
    error: Option<String>,
}

/// Trades the account's token for an API key, and keeps the token to do it
/// again.
async fn exchange_key(
    client: &reqwest::Client,
    key: &AccountKey,
    account_token: &str,
) -> Result<AccountTokens, AccountError> {
    let mut request = client
        .post(&key.url)
        .header(ACCEPT, "application/json")
        .header(CONTENT_TYPE, "application/json")
        .bearer_auth(account_token);
    for (name, value) in &key.headers {
        request = request.header(name, value);
    }
    let response = request.body("{}").send().await?;
    let status = response.status();
    let body: KeyResponse = serde_json::from_slice(&response.bytes().await?).unwrap_or_default();
    // The code only: the answer's other words could hold the key.
    let code = body
        .error
        .filter(|code| code.len() <= 64 && !code.contains(char::is_whitespace))
        .unwrap_or_else(|| format!("HTTP {status}"));
    match status {
        StatusCode::TOO_MANY_REQUESTS => return Err(AccountError::RateLimited),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            return Err(AccountError::Unauthorized(code))
        }
        _ if !status.is_success() => return Err(AccountError::NoKey(format!(": {code}"))),
        _ => {}
    }
    let filled = |text: &String| !text.is_empty();
    let setup = body.action_url.filter(filled);
    let setup = setup.or(body.require_payment_action_url.filter(filled));
    let api_key = body.api_key.filter(filled).ok_or_else(|| {
        let setup = setup.map(|url| format!(". Complete setup at {url}."));
        AccountError::NoKey(setup.unwrap_or_default())
    })?;
    Ok(AccountTokens {
        access_token: api_key,
        refresh_token: Some(account_token.into()),
        expires_at_unix: Some(now_unix() + i64::from(key.lasts)),
        scope: String::new(),
        token_type: "Bearer".into(),
        expires_in: None,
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
        .form(&[("client_id", sign_in.client_id)])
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
    let verification_uri_complete =
        required(body.verification_uri_complete, "verification_uri_complete")?;
    Ok(DeviceLogin {
        device_code: required(body.device_code, "device_code")?,
        user_code: required(body.user_code, "user_code")?,
        verification_uri: body
            .verification_uri
            .filter(|uri| !uri.is_empty())
            .unwrap_or_else(|| verification_uri_complete.clone()),
        verification_uri_complete: Some(verification_uri_complete),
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
            first_poll: FirstPoll::Immediate,
            http: DevicePollHttp::Json,
        },
        |status, body: TokenResponse| {
            if status.is_success() {
                return DevicePollStep::Tokens(body);
            }
            if let Some(step) = standard_device_poll_step(body.error.as_deref()) {
                return step;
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
