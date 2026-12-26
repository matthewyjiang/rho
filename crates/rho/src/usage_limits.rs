pub(crate) mod cliproxyapi;
mod collector;
pub(crate) mod probe;
pub(crate) use collector::{Credentials, Limits, Profiles};

use std::{future::Future, marker::PhantomData, pin::Pin, sync::Arc, time::SystemTime};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use {
    rho_providers::auth::{
        kimi_oauth::{refresh_kimi_tokens, KimiOAuthError},
        xai_token::refresh_xai_tokens,
    },
    rho_providers::credentials::{
        load_codex_tokens, load_kimi_tokens, load_provider_api_key, load_xai_tokens,
        save_refreshed_kimi_tokens, save_refreshed_xai_tokens, CodexTokens, CredentialStore,
        KimiTokens, XaiTokens,
    },
    rho_providers::provider::{KIMI_TOKENS_ACCOUNT, XAI_TOKENS_ACCOUNT},
    rho_providers::providers::openai::auth::{refresh_codex_token, CodexAuthSource},
};

const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const CODEX_ACCOUNT_HEADER: &str = "ChatGPT-Account-Id";
const KIMI_USAGE_URL: &str = "https://api.kimi.com/coding/v1/usages";
const XAI_BILLING_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
const XAI_TOKEN_AUTH_HEADER: &str = "xai-grok-cli";
const XAI_CLIENT_VERSION: &str = "0.2.93";
const OPENCODE_GO_USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ProviderUsageLimits {
    pub windows: Vec<UsageLimitWindow>,
    pub partial: bool,
}

impl ProviderUsageLimits {
    /// Only reported meters belong here. A missing optional meter isn't an
    /// error, but a meter we could not read must not erase the last good set.
    fn reported(meters: impl IntoIterator<Item = Option<UsageLimitWindow>>) -> Self {
        let mut report = Self::default();
        for meter in meters {
            match meter {
                Some(window) => report.windows.push(window),
                None => report.partial = true,
            }
        }
        report
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageLimitWindow {
    pub label: String,
    /// Remaining percent when the source reported utilization.
    pub remaining_percent: Option<f64>,
    /// Reset instant when the source reported one.
    pub resets_at_unix: Option<i64>,
    /// Optional status note (warning, overage, observation age, …).
    pub note: Option<String>,
}

/// One connected source `/limits` can query live.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UsageProviderKind {
    Codex,
    KimiCode,
    OpenCodeGo,
    Xai,
    /// `agy usage --json`, when `agy` is on the user's `PATH`.
    Antigravity,
    ClaudeCode,
}

/// Why a live usage read did not return percentages. Surfaced in `/limits`
/// headings so a throttled read is not mistaken for a broken one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageFailure {
    /// The usage endpoint throttled the read; retrying later works.
    RateLimited,
    /// Any other failure (network, auth, partial data).
    Other,
}

#[derive(Debug, Error)]
pub enum UsageLimitsError {
    #[error("could not select the credential store")]
    StoreUnavailable,
    #[error("unusable usage report")]
    InvalidReport,
    #[error("could not load credentials: {0}")]
    Credentials(#[from] rho_providers::credentials::CredentialError),
    #[error("{provider} usage request failed: {source}")]
    Request {
        provider: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("could not refresh {provider} OAuth credentials: {detail}")]
    Refresh {
        provider: &'static str,
        detail: String,
    },
    #[error("{provider} usage command failed: {detail}")]
    Command {
        provider: &'static str,
        detail: String,
    },
    #[error("{provider} credentials are no longer valid; run {login}")]
    Unauthorized {
        provider: &'static str,
        login: &'static str,
    },
}

impl UsageLimitsError {
    /// Only an HTTP 429 from the usage endpoint is a rate limit.
    pub fn failure(&self) -> UsageFailure {
        match self {
            Self::Request { source, .. }
                if source.status() == Some(reqwest::StatusCode::TOO_MANY_REQUESTS) =>
            {
                UsageFailure::RateLimited
            }
            Self::Request { .. }
            | Self::StoreUnavailable
            | Self::InvalidReport
            | Self::Credentials(_)
            | Self::Refresh { .. }
            | Self::Command { .. }
            | Self::Unauthorized { .. } => UsageFailure::Other,
        }
    }

    /// Labels a transport failure with the provider that produced it.
    fn request(provider: &'static str) -> impl Fn(reqwest::Error) -> Self {
        move |source| Self::Request { provider, source }
    }
}

/// Rejects error statuses and decodes a provider usage payload.
async fn decode_usage_payload<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    provider: &'static str,
) -> Result<T, UsageLimitsError> {
    let mut response = response
        .error_for_status()
        .map_err(UsageLimitsError::request(provider))?;
    if !response.status().is_success() {
        return Err(UsageLimitsError::InvalidReport);
    }
    // Use the existing CLI report budget for HTTP reports too. The largest
    // token provider fixture in usage_limits_tests.rs is under 1 KiB.
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(UsageLimitsError::request(provider))?
    {
        if bytes.len() + chunk.len() > crate::cli_runtime::PROBE_OUTPUT_CAP_BYTES {
            return Err(UsageLimitsError::InvalidReport);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| UsageLimitsError::InvalidReport)
}

/// Finishes the request/refresh/retry ladder shared by every usage source.
///
/// `first` is the initial response. When it fails auth and `refresh_and_retry`
/// returns a new response, that response is used instead. A still-failing
/// status becomes [`UsageLimitsError::Unauthorized`].
async fn finish_auth_retry<RefreshFut>(
    provider: &'static str,
    login: &'static str,
    is_auth_failure: impl Fn(reqwest::StatusCode) -> bool,
    first: Result<reqwest::Response, reqwest::Error>,
    refresh_and_retry: impl FnOnce() -> RefreshFut,
) -> Result<reqwest::Response, UsageLimitsError>
where
    RefreshFut: Future<Output = Result<Option<reqwest::Response>, UsageLimitsError>>,
{
    let mut response = first.map_err(UsageLimitsError::request(provider))?;
    if is_auth_failure(response.status()) {
        if let Some(retry) = refresh_and_retry().await? {
            response = retry;
        }
    }
    if is_auth_failure(response.status()) {
        return Err(UsageLimitsError::Unauthorized { provider, login });
    }
    Ok(response)
}

fn unauthorized_status(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::UNAUTHORIZED
}

fn unauthorized_or_forbidden(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN
}

/// HTTP client plus the endpoint a usage source queries.
struct UsageEndpoint {
    client: reqwest::Client,
    url: String,
}

impl UsageEndpoint {
    fn new(client: reqwest::Client, url: &str) -> Self {
        Self {
            client,
            url: url.into(),
        }
    }

    #[cfg(test)]
    fn with_url(url: String) -> Self {
        Self {
            client: crate::reqwest_client(),
            url,
        }
    }

    fn client(&self) -> &reqwest::Client {
        &self.client
    }

    fn get(&self) -> reqwest::RequestBuilder {
        self.client.get(&self.url)
    }
}

/// Credentials a provider resolved, paired with where they came from.
/// `Ok(None)` means the provider is not connected.
type ConfiguredTokens<T, S> = Result<Option<(T, S)>, UsageLimitsError>;

/// Where an env-or-store provider found its active credentials. Only stored
/// credentials may be refreshed and persisted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum TokenAuthSource {
    Env,
    Store,
}

/// Boxed future returned by [`UsageProvider::refresh`].
type RefreshFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<Option<T>, UsageLimitsError>> + Send + 'a>>;

/// Token-authenticated usage endpoint. [`TokenUsageSource`] owns the shared ladder.
trait UsageProvider: Send + Sync + 'static {
    type Tokens: Clone + Serialize + Send + Sync + 'static;
    type Payload: serde::de::DeserializeOwned + Send;

    /// Name shown to the user and carried on [`UsageLimitsError`].
    const PROVIDER: &'static str;
    /// Command that reconnects this provider once its credentials expire.
    const LOGIN: &'static str;
    const URL: &'static str;

    /// Reports whether a status means the endpoint rejected the credentials.
    fn is_auth_failure(status: reqwest::StatusCode) -> bool {
        unauthorized_status(status)
    }

    /// Resolves credentials from the environment or the credential store.
    /// `Ok(None)` means the provider is not connected, not that it failed.
    fn configured_tokens(
        store: &dyn CredentialStore,
    ) -> ConfiguredTokens<Self::Tokens, TokenAuthSource>;

    /// Applies provider authentication and headers to a prepared request.
    fn authorize(
        request: reqwest::RequestBuilder,
        tokens: &Self::Tokens,
    ) -> reqwest::RequestBuilder;

    /// Refresh rejected credentials; `Ok(None)` becomes unauthorized.
    fn refresh<'a>(
        client: &'a reqwest::Client,
        store: &'a dyn CredentialStore,
        tokens: &'a Self::Tokens,
        source: TokenAuthSource,
    ) -> RefreshFuture<'a, Self::Tokens>;

    /// Decoded payload → reported windows.
    fn windows(payload: Self::Payload) -> ProviderUsageLimits;
}

/// Queries one [`UsageProvider`] endpoint, refreshing credentials once when
/// the first attempt is rejected.
struct TokenUsageSource<P: UsageProvider> {
    endpoint: UsageEndpoint,
    provider: PhantomData<fn() -> P>,
}

impl<P: UsageProvider> TokenUsageSource<P> {
    fn new(client: reqwest::Client) -> Self {
        Self {
            endpoint: UsageEndpoint::new(client, P::URL),
            provider: PhantomData,
        }
    }

    #[cfg(test)]
    fn with_endpoint(endpoint: String) -> Self {
        Self {
            endpoint: UsageEndpoint::with_url(endpoint),
            provider: PhantomData,
        }
    }

    async fn request(&self, tokens: &P::Tokens) -> Result<reqwest::Response, reqwest::Error> {
        P::authorize(self.endpoint.get(), tokens).send().await
    }

    async fn fetch_with_tokens(
        &self,
        store: Arc<dyn CredentialStore>,
        tokens: &mut P::Tokens,
        source: TokenAuthSource,
    ) -> Result<ProviderUsageLimits, UsageLimitsError> {
        let response = finish_auth_retry(
            P::PROVIDER,
            P::LOGIN,
            P::is_auth_failure,
            self.request(tokens).await,
            || async {
                // The provider refresh includes a synchronous, fenced keyring
                // read and conditional write. Keep the entire operation off
                // the executor, including Codex's internal persistence.
                let client = self.endpoint.client().clone();
                let previous = tokens.clone();
                let pending = crate::credential_store::renewals::begin()
                    .ok_or(UsageLimitsError::InvalidReport)?;
                let rotated = tokio::task::spawn_blocking(move || {
                    let _pending = pending;
                    tokio::runtime::Handle::current().block_on(P::refresh(
                        &client,
                        store.as_ref(),
                        &previous,
                        source,
                    ))
                })
                .await
                .map_err(|_| UsageLimitsError::InvalidReport)??;
                let Some(refreshed) = rotated else {
                    return Ok(None);
                };
                *tokens = refreshed;
                self.request(tokens)
                    .await
                    .map(Some)
                    .map_err(UsageLimitsError::request(P::PROVIDER))
            },
        )
        .await?;
        let payload: P::Payload = decode_usage_payload(response, P::PROVIDER).await?;
        Ok(P::windows(payload))
    }
}

struct CodexUsage;

impl UsageProvider for CodexUsage {
    type Tokens = CodexTokens;
    type Payload = CodexUsagePayload;

    const PROVIDER: &'static str = "Codex";
    const LOGIN: &'static str = "/login openai-codex";
    const URL: &'static str = CODEX_USAGE_URL;

    fn configured_tokens(
        store: &dyn CredentialStore,
    ) -> ConfiguredTokens<CodexTokens, TokenAuthSource> {
        if let Some(access_token) = store.environment_variable("CODEX_ACCESS_TOKEN") {
            return Ok(Some((
                CodexTokens {
                    access_token,
                    refresh_token: None,
                    id_token: None,
                    account_id: store.environment_variable("CODEX_ACCOUNT_ID"),
                },
                TokenAuthSource::Env,
            )));
        }
        Ok(load_codex_tokens(store)?.map(|tokens| (tokens, TokenAuthSource::Store)))
    }

    fn authorize(
        request: reqwest::RequestBuilder,
        tokens: &CodexTokens,
    ) -> reqwest::RequestBuilder {
        let request = request
            .bearer_auth(&tokens.access_token)
            .header(reqwest::header::CACHE_CONTROL, "no-store");
        match &tokens.account_id {
            Some(account_id) => request.header(CODEX_ACCOUNT_HEADER, account_id),
            None => request,
        }
    }

    fn refresh<'a>(
        client: &'a reqwest::Client,
        store: &'a dyn CredentialStore,
        tokens: &'a CodexTokens,
        source: TokenAuthSource,
    ) -> RefreshFuture<'a, CodexTokens> {
        Box::pin(async move {
            let (TokenAuthSource::Store, Some(refresh_token)) =
                (source, tokens.refresh_token.as_deref())
            else {
                return Ok(None);
            };
            refresh_codex_token(client, store, refresh_token, CodexAuthSource::Store, tokens)
                .await
                .map(Some)
                .map_err(|error| UsageLimitsError::Refresh {
                    provider: Self::PROVIDER,
                    detail: error.to_string(),
                })
        })
    }

    fn windows(payload: CodexUsagePayload) -> ProviderUsageLimits {
        payload.windows()
    }
}

struct KimiUsage;

impl KimiUsage {
    fn configured_tokens_from(
        store: &dyn CredentialStore,
        env_access_token: Option<String>,
    ) -> ConfiguredTokens<KimiTokens, TokenAuthSource> {
        if let Some(access_token) = env_access_token.filter(|token| !token.trim().is_empty()) {
            return Ok(Some((
                KimiTokens {
                    access_token,
                    refresh_token: None,
                    expires_at_unix: None,
                    scope: String::new(),
                    token_type: "Bearer".into(),
                    expires_in: None,
                },
                TokenAuthSource::Env,
            )));
        }
        Ok(load_kimi_tokens(store)?.map(|tokens| (tokens, TokenAuthSource::Store)))
    }
}

impl UsageProvider for KimiUsage {
    type Tokens = KimiTokens;
    type Payload = KimiUsagePayload;

    const PROVIDER: &'static str = "Kimi Code";
    const LOGIN: &'static str = "/login kimi-code";
    const URL: &'static str = KIMI_USAGE_URL;

    fn configured_tokens(
        store: &dyn CredentialStore,
    ) -> ConfiguredTokens<KimiTokens, TokenAuthSource> {
        Self::configured_tokens_from(store, store.environment_variable("KIMI_ACCESS_TOKEN"))
    }

    fn authorize(request: reqwest::RequestBuilder, tokens: &KimiTokens) -> reqwest::RequestBuilder {
        request
            .bearer_auth(&tokens.access_token)
            .header(reqwest::header::ACCEPT, "application/json")
    }

    fn refresh<'a>(
        client: &'a reqwest::Client,
        store: &'a dyn CredentialStore,
        tokens: &'a KimiTokens,
        source: TokenAuthSource,
    ) -> RefreshFuture<'a, KimiTokens> {
        Box::pin(async move {
            if source != TokenAuthSource::Store {
                return Ok(None);
            }
            let (gate, pinned) = store.renewal_gate(KIMI_TOKENS_ACCOUNT)?;
            let _guard = gate.lock().await;
            let store = pinned.as_deref().unwrap_or(store);
            let Some(current) = fresh_tokens::<KimiTokens>(store, KIMI_TOKENS_ACCOUNT)? else {
                return Ok(None);
            };
            if &current != tokens
                && current
                    .expires_at_unix
                    .is_none_or(|expiry| expiry > now_unix())
            {
                return Ok(Some(current));
            }
            let Some(refresh_token) = current.refresh_token.as_deref() else {
                return Ok(None);
            };
            let refreshed = refresh_kimi_tokens(client, refresh_token)
                .await
                .map_err(|error| UsageLimitsError::Refresh {
                    provider: Self::PROVIDER,
                    detail: match error {
                        KimiOAuthError::Timeout => {
                            "timed out renewing Kimi credentials; try again".into()
                        }
                        KimiOAuthError::Request(_)
                        | KimiOAuthError::Unauthorized(_)
                        | KimiOAuthError::Device(_)
                        | KimiOAuthError::InvalidToken(_) => error.to_string(),
                    },
                })?;
            save_refreshed_kimi_tokens(store, &current, &refreshed)?;
            Ok(Some(refreshed))
        })
    }

    fn windows(payload: KimiUsagePayload) -> ProviderUsageLimits {
        payload.windows()
    }
}

struct XaiUsage;

impl XaiUsage {
    fn configured_tokens_from(
        store: &dyn CredentialStore,
        env_access_token: Option<String>,
    ) -> ConfiguredTokens<XaiTokens, TokenAuthSource> {
        if let Some(access_token) = env_access_token.filter(|token| !token.trim().is_empty()) {
            return Ok(Some((
                XaiTokens {
                    access_token,
                    refresh_token: None,
                    expires_at_unix: None,
                    id_token: None,
                },
                TokenAuthSource::Env,
            )));
        }
        Ok(load_xai_tokens(store)?.map(|tokens| (tokens, TokenAuthSource::Store)))
    }
}

impl UsageProvider for XaiUsage {
    type Tokens = XaiTokens;
    type Payload = XaiBillingPayload;

    const PROVIDER: &'static str = "SpaceXSI";
    const LOGIN: &'static str = "/login xai-oauth";
    const URL: &'static str = XAI_BILLING_URL;

    fn is_auth_failure(status: reqwest::StatusCode) -> bool {
        unauthorized_or_forbidden(status)
    }

    fn configured_tokens(
        store: &dyn CredentialStore,
    ) -> ConfiguredTokens<XaiTokens, TokenAuthSource> {
        Self::configured_tokens_from(store, store.environment_variable("XAI_ACCESS_TOKEN"))
    }

    fn authorize(request: reqwest::RequestBuilder, tokens: &XaiTokens) -> reqwest::RequestBuilder {
        request
            .bearer_auth(&tokens.access_token)
            .header("x-xai-token-auth", XAI_TOKEN_AUTH_HEADER)
            .header("x-grok-client-version", XAI_CLIENT_VERSION)
            .header(
                reqwest::header::USER_AGENT,
                format!(
                    "rho/{}/grok-shell/{XAI_CLIENT_VERSION}",
                    env!("CARGO_PKG_VERSION")
                ),
            )
            .header(reqwest::header::ACCEPT, "application/json")
    }

    fn refresh<'a>(
        client: &'a reqwest::Client,
        store: &'a dyn CredentialStore,
        tokens: &'a XaiTokens,
        source: TokenAuthSource,
    ) -> RefreshFuture<'a, XaiTokens> {
        Box::pin(async move {
            if source != TokenAuthSource::Store {
                return Ok(None);
            }
            let (gate, pinned) = store.renewal_gate(XAI_TOKENS_ACCOUNT)?;
            let _guard = gate.lock().await;
            let store = pinned.as_deref().unwrap_or(store);
            let Some(current) = fresh_tokens::<XaiTokens>(store, XAI_TOKENS_ACCOUNT)? else {
                return Ok(None);
            };
            if &current != tokens
                && current
                    .expires_at_unix
                    .is_none_or(|expiry| expiry > now_unix())
            {
                return Ok(Some(current));
            }
            let Some(refresh_token) = current.refresh_token.as_deref() else {
                return Ok(None);
            };
            let refreshed = refresh_xai_tokens(client, refresh_token, &current)
                .await
                .map_err(|error| UsageLimitsError::Refresh {
                    provider: Self::PROVIDER,
                    detail: error.to_string(),
                })?;
            save_refreshed_xai_tokens(store, &current, &refreshed)?;
            Ok(Some(refreshed))
        })
    }

    fn windows(payload: XaiBillingPayload) -> ProviderUsageLimits {
        payload.windows()
    }
}

struct OpenCodeGoUsage;

#[derive(Clone, PartialEq, Eq, Serialize)]
struct OpenCodeGoKey(String);

/// Redacted so assertion and log output never print the secret; credential
/// types in this codebase must not expose their value through `Debug`.
impl std::fmt::Debug for OpenCodeGoKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenCodeGoKey(redacted)")
    }
}

impl OpenCodeGoUsage {
    fn configured_tokens_from(
        store: &dyn CredentialStore,
        env_api_key: Option<String>,
    ) -> ConfiguredTokens<OpenCodeGoKey, TokenAuthSource> {
        if let Some(api_key) = env_api_key.filter(|key| !key.trim().is_empty()) {
            return Ok(Some((OpenCodeGoKey(api_key), TokenAuthSource::Env)));
        }
        Ok(load_provider_api_key(store, "opencode-go")?
            .filter(|key| !key.trim().is_empty())
            .map(|key| (OpenCodeGoKey(key), TokenAuthSource::Store)))
    }
}

impl UsageProvider for OpenCodeGoUsage {
    type Tokens = OpenCodeGoKey;
    type Payload = OpenCodeGoUsagePayload;

    const PROVIDER: &'static str = "OpenCode Go";
    const LOGIN: &'static str = "/login opencode-go";
    const URL: &'static str = OPENCODE_GO_USAGE_URL;

    fn configured_tokens(
        store: &dyn CredentialStore,
    ) -> ConfiguredTokens<OpenCodeGoKey, TokenAuthSource> {
        Self::configured_tokens_from(store, store.environment_variable("OPENCODE_API_KEY"))
    }

    fn authorize(
        request: reqwest::RequestBuilder,
        tokens: &OpenCodeGoKey,
    ) -> reqwest::RequestBuilder {
        request
            .bearer_auth(&tokens.0)
            .header(reqwest::header::ACCEPT, "application/json")
    }

    fn refresh<'a>(
        _client: &'a reqwest::Client,
        _store: &'a dyn CredentialStore,
        _tokens: &'a OpenCodeGoKey,
        _source: TokenAuthSource,
    ) -> RefreshFuture<'a, OpenCodeGoKey> {
        Box::pin(async move { Ok(None) })
    }

    fn windows(payload: OpenCodeGoUsagePayload) -> ProviderUsageLimits {
        payload.windows()
    }
}

#[derive(Deserialize)]
struct CodexUsagePayload {
    rate_limit: Option<CodexRateLimit>,
}

#[derive(Deserialize)]
struct CodexRateLimit {
    primary_window: Option<CodexLimitWindow>,
    secondary_window: Option<CodexLimitWindow>,
}

#[derive(Deserialize)]
struct CodexLimitWindow {
    used_percent: f64,
    limit_window_seconds: i64,
    reset_at: i64,
}

impl CodexUsagePayload {
    fn windows(self) -> ProviderUsageLimits {
        let windows = self
            .rate_limit
            .into_iter()
            .flat_map(|limits| [limits.primary_window, limits.secondary_window])
            .flatten()
            .map(UsageLimitWindow::from)
            .collect();
        ProviderUsageLimits {
            windows,
            partial: false,
        }
    }
}

impl From<CodexLimitWindow> for UsageLimitWindow {
    fn from(window: CodexLimitWindow) -> Self {
        Self {
            label: window_label(window.limit_window_seconds),
            remaining_percent: Some((100.0 - window.used_percent).clamp(0.0, 100.0)),
            resets_at_unix: Some(window.reset_at),
            note: None,
        }
    }
}

#[derive(Deserialize)]
struct KimiUsagePayload {
    usage: Option<KimiUsageDetail>,
    #[serde(default)]
    limits: Vec<KimiUsageLimit>,
}

#[derive(Deserialize)]
struct KimiUsageLimit {
    window: Option<KimiUsageWindow>,
    detail: KimiUsageDetail,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KimiUsageWindow {
    duration: i64,
    time_unit: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KimiUsageDetail {
    limit: KimiNumber,
    used: Option<KimiNumber>,
    remaining: Option<KimiNumber>,
    reset_time: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum KimiNumber {
    Number(f64),
    String(String),
}

impl KimiNumber {
    fn value(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::String(value) => value.parse::<f64>().ok().filter(|n| n.is_finite()),
        }
    }
}

impl KimiUsagePayload {
    fn windows(self) -> ProviderUsageLimits {
        ProviderUsageLimits::reported(
            self.limits
                .into_iter()
                .map(|limit| {
                    let label = limit
                        .window
                        .as_ref()
                        .and_then(KimiUsageWindow::label)
                        .unwrap_or_else(|| "Usage".into());
                    limit.detail.into_window(label)
                })
                .chain(
                    self.usage
                        .into_iter()
                        .map(|detail| detail.into_window("Weekly".into())),
                ),
        )
    }
}

impl KimiUsageWindow {
    fn label(&self) -> Option<String> {
        let seconds = if self.time_unit.contains("MINUTE") {
            self.duration.checked_mul(60)?
        } else if self.time_unit.contains("HOUR") {
            self.duration.checked_mul(60 * 60)?
        } else if self.time_unit.contains("DAY") {
            self.duration.checked_mul(24 * 60 * 60)?
        } else {
            return None;
        };
        Some(window_label(seconds))
    }
}

impl KimiUsageDetail {
    fn into_window(self, label: String) -> Option<UsageLimitWindow> {
        let limit = self.limit.value()?;
        if limit <= 0.0 {
            return None;
        }
        let remaining = self
            .remaining
            .as_ref()
            .and_then(KimiNumber::value)
            .or_else(|| {
                self.used
                    .as_ref()
                    .and_then(KimiNumber::value)
                    .map(|used| limit - used)
            })?;
        Some(UsageLimitWindow {
            label,
            remaining_percent: Some((remaining / limit * 100.0).clamp(0.0, 100.0)),
            resets_at_unix: Some(parse_unix_timestamp(&self.reset_time)?),
            note: None,
        })
    }
}

#[derive(Deserialize)]
struct XaiBillingPayload {
    config: Option<XaiBillingConfig>,
    #[serde(flatten)]
    root: XaiBillingConfig,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct XaiBillingConfig {
    credit_usage_percent: Option<f64>,
    current_period: Option<XaiBillingPeriod>,
    billing_period_end: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct XaiBillingPeriod {
    #[serde(rename = "type")]
    kind: Option<String>,
    end: Option<String>,
}

impl XaiBillingPayload {
    fn windows(self) -> ProviderUsageLimits {
        let config = self.config.unwrap_or(self.root);
        let Some(used_percent) = config.credit_usage_percent else {
            return ProviderUsageLimits::default();
        };
        let period = config.current_period;
        let label = period
            .as_ref()
            .and_then(|period| period.kind.as_deref())
            .map(xai_period_label)
            .unwrap_or("Usage");
        let Some(resets_at_unix) = period
            .and_then(|period| period.end)
            .or(config.billing_period_end)
            .and_then(|value| parse_unix_timestamp(&value))
        else {
            return ProviderUsageLimits::reported([None]);
        };
        ProviderUsageLimits::reported([Some(UsageLimitWindow {
            label: label.into(),
            remaining_percent: Some((100.0 - used_percent).clamp(0.0, 100.0)),
            resets_at_unix: Some(resets_at_unix),
            note: None,
        })])
    }
}

#[derive(Deserialize)]
struct OpenCodeGoUsagePayload {
    usage: Option<OpenCodeGoUsageWindows>,
}

#[derive(Deserialize)]
struct OpenCodeGoUsageWindows {
    rolling: Option<OpenCodeGoUsageWindow>,
    weekly: Option<OpenCodeGoUsageWindow>,
    monthly: Option<OpenCodeGoUsageWindow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenCodeGoUsageWindow {
    status: Option<String>,
    percent: Option<f64>,
    resets_at: Option<String>,
}

impl OpenCodeGoUsagePayload {
    fn windows(self) -> ProviderUsageLimits {
        let Some(usage) = self.usage else {
            return ProviderUsageLimits::default();
        };
        ProviderUsageLimits::reported(
            [
                ("5-hour", usage.rolling),
                ("Weekly", usage.weekly),
                ("Monthly", usage.monthly),
            ]
            .into_iter()
            .filter_map(|(label, window)| window.map(|window| window.into_window(label))),
        )
    }
}

impl OpenCodeGoUsageWindow {
    fn into_window(self, label: &str) -> Option<UsageLimitWindow> {
        let used = self.percent?;
        Some(UsageLimitWindow {
            label: label.into(),
            remaining_percent: Some((100.0 - used).clamp(0.0, 100.0)),
            resets_at_unix: self.resets_at.as_deref().and_then(parse_unix_timestamp),
            note: match self.status.as_deref() {
                Some("rate-limited") => Some("rate-limited".into()),
                _ => None,
            },
        })
    }
}

fn xai_period_label(kind: &str) -> &'static str {
    match kind {
        "USAGE_PERIOD_TYPE_WEEKLY" => "Weekly",
        "USAGE_PERIOD_TYPE_MONTHLY" => "Monthly",
        "USAGE_PERIOD_TYPE_DAILY" => "Daily",
        _ => "Usage",
    }
}

fn fresh_tokens<T: serde::de::DeserializeOwned>(
    store: &dyn CredentialStore,
    account: &str,
) -> Result<Option<T>, UsageLimitsError> {
    Ok(store
        .get_secret_fresh(account)?
        .and_then(|raw| serde_json::from_str(&raw).ok()))
}

fn parse_unix_timestamp(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|value| value.timestamp())
        .ok()
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.fZ")
                .ok()
                .map(|value| value.and_utc().timestamp())
        })
}

fn window_label(seconds: i64) -> String {
    const HOUR: i64 = 60 * 60;
    const DAY: i64 = 24 * HOUR;
    const WEEK: i64 = 7 * DAY;
    if approximately(seconds, 5 * HOUR) {
        "5-hour".into()
    } else if approximately(seconds, WEEK) {
        "Weekly".into()
    } else if approximately(seconds, DAY) {
        "Daily".into()
    } else if seconds >= DAY && seconds % DAY == 0 {
        format!("{}-day", seconds / DAY)
    } else if seconds >= HOUR && seconds % HOUR == 0 {
        format!("{}-hour", seconds / HOUR)
    } else {
        "Usage".into()
    }
}

fn approximately(actual: i64, expected: i64) -> bool {
    actual >= expected * 95 / 100 && actual <= expected * 105 / 100
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64)
}

#[cfg(test)]
#[path = "usage_limits_tests.rs"]
mod tests;
