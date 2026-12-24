//! Bedrock transport for the Anthropic Messages adapter.
//!
//! The request body is the Messages body without `model` and `stream`, with
//! `anthropic_version` and any beta in `anthropic_beta`. Turns go to
//! `InvokeModelWithResponseStream`; when the caller's IAM policy denies
//! streaming (`AccessDeniedException`), the transport falls back to
//! `InvokeModel` and stays there for the provider's lifetime.
//!
//! Requests are signed with SigV4 from the credentials
//! `aws configure export-credentials` prints, or carry a Bedrock API key
//! from `AWS_BEARER_TOKEN_BEDROCK` when that is set. A request refused for
//! expired or invalid credentials is signed again once with a fresh export.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::StreamExt;
use serde_json::Value;
use url::Url;

use crate::{
    aws::{self, sigv4, AwsCliCredentials, AwsCredentials, AwsEnvironment},
    model::{ModelError, ProviderReportedErrorKind},
    protocol::anthropic_messages::{handle_anthropic_stream_event, AnthropicSseState},
    provider_backend::{
        stream_timeout::{StreamIdleDeadline, STREAM_IDLE_TIMEOUT},
        ModelEvent, ModelResponse,
    },
};

mod event_stream;
mod model_id;

pub(crate) use model_id::anthropic_model_id;

/// The Messages API version Bedrock takes in the request body.
const BEDROCK_ANTHROPIC_VERSION: &str = "bedrock-2023-05-31";
const SIGNING_SERVICE: &str = "bedrock";

/// How requests prove the caller's identity.
pub(crate) enum BedrockAuth {
    SigV4(AwsCliCredentials),
    /// A Bedrock API key, sent as a bearer token.
    ApiKey(String),
}

/// A request for [`BedrockAuth::send`]. The body is signed as sent.
pub(crate) struct SignedRequest<'a> {
    pub(crate) method: reqwest::Method,
    pub(crate) url: &'a Url,
    /// Headers sent and signed; names are lowercase.
    pub(crate) headers: &'a [(&'a str, &'a str)],
    pub(crate) body: Vec<u8>,
    pub(crate) region: &'a str,
}

impl BedrockAuth {
    /// The API key when the environment sets one, else credentials the AWS
    /// CLI exports for `profile` (or the profile the environment selects).
    pub(crate) fn from_environment(env: AwsEnvironment, profile: Option<String>) -> Self {
        match env.get("AWS_BEARER_TOKEN_BEDROCK") {
            Some(key) => Self::ApiKey(key.to_owned()),
            None => Self::SigV4(AwsCliCredentials::new(env, profile)),
        }
    }

    /// Sends `request` with authentication. When AWS refuses SigV4
    /// credentials as expired or badly signed, as after they were rotated
    /// before their stated expiry, exports them again and resends once.
    pub(crate) async fn send(
        &self,
        client: &reqwest::Client,
        request: SignedRequest<'_>,
    ) -> Result<reqwest::Response, ModelError> {
        match self {
            Self::ApiKey(key) => {
                send_with(
                    client,
                    &request,
                    &[("authorization", format!("Bearer {key}"))],
                )
                .await
            }
            Self::SigV4(source) => {
                let credentials = source.credentials().await?;
                let response = send_with(client, &request, &sign(&request, &credentials)).await?;
                if !credentials_refused(&response) {
                    return Ok(response);
                }
                let credentials = source.replace(&credentials).await?;
                send_with(client, &request, &sign(&request, &credentials)).await
            }
        }
    }
}

fn sign(request: &SignedRequest<'_>, credentials: &AwsCredentials) -> sigv4::SignedHeaders {
    sigv4::sign(
        request.method.as_str(),
        request.url,
        request.headers,
        &request.body,
        credentials,
        &sigv4::SigningScope {
            region: request.region,
            service: SIGNING_SERVICE,
            time: SystemTime::now(),
        },
    )
}

async fn send_with(
    client: &reqwest::Client,
    request: &SignedRequest<'_>,
    auth_headers: &[(&'static str, String)],
) -> Result<reqwest::Response, ModelError> {
    let mut builder = client.request(request.method.clone(), request.url.clone());
    for (name, value) in request.headers {
        builder = builder.header(*name, *value);
    }
    for (name, value) in auth_headers {
        builder = builder.header(*name, value);
    }
    if !request.body.is_empty() {
        builder = builder.body(request.body.clone());
    }
    Ok(builder.send().await?)
}

/// True for a 403 that blames the credentials rather than the policy:
/// `ExpiredTokenException` or `InvalidSignatureException`.
fn credentials_refused(response: &reqwest::Response) -> bool {
    response.status() == reqwest::StatusCode::FORBIDDEN
        && error_type(response).is_some_and(|kind| {
            kind.starts_with("ExpiredTokenException")
                || kind.starts_with("InvalidSignatureException")
        })
}

fn error_type(response: &reqwest::Response) -> Option<&str> {
    response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
}

/// Where Bedrock requests go and how they are signed.
pub(crate) struct BedrockTransport {
    client: reqwest::Client,
    runtime_base: Url,
    region: String,
    auth: BedrockAuth,
    streaming_denied: AtomicBool,
}

impl BedrockTransport {
    /// `endpoint` is the configured runtime endpoint, whose host names the
    /// region (`bedrock-runtime.{region}.…`). Without one, the region comes
    /// from `AWS_REGION` or `AWS_DEFAULT_REGION`. `profile` is the AWS
    /// profile to export credentials for; `None` lets `AWS_PROFILE` choose.
    pub(crate) fn new(
        client: reqwest::Client,
        endpoint: Option<Url>,
        env: AwsEnvironment,
        profile: Option<String>,
    ) -> Result<Self, ModelError> {
        let (runtime_base, region) = resolve_endpoint(endpoint, &env)?;
        Ok(Self {
            auth: BedrockAuth::from_environment(env, profile),
            client,
            runtime_base,
            region,
            streaming_denied: AtomicBool::new(false),
        })
    }

    /// A transport at `runtime_base`, for tests that serve Bedrock locally.
    #[cfg(test)]
    pub(crate) fn at(
        client: reqwest::Client,
        runtime_base: Url,
        region: &str,
        auth: BedrockAuth,
    ) -> Self {
        Self {
            client,
            runtime_base,
            region: region.to_owned(),
            auth,
            streaming_denied: AtomicBool::new(false),
        }
    }

    /// `InvokeModel`: one JSON response.
    pub(crate) async fn invoke(&self, model: &str, body: Value) -> Result<Value, ModelError> {
        let response = self.post(model, "invoke", &body).await?;
        let response = crate::provider_backend::http_error::error_for_status(response).await?;
        Ok(response.json().await?)
    }

    /// `InvokeModelWithResponseStream`, or `InvokeModel` once streaming has
    /// been denied. Returns `None` in that case, and the caller completes
    /// the turn without streaming.
    pub(crate) async fn invoke_stream(
        &self,
        model: &str,
        body: &Value,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
    ) -> Result<Option<ModelResponse>, ModelError> {
        if self.streaming_denied.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let response = self
            .post(model, "invoke-with-response-stream", body)
            .await?;
        if streaming_access_denied(&response) {
            self.streaming_denied.store(true, Ordering::Relaxed);
            return Ok(None);
        }
        let response = crate::provider_backend::http_error::error_for_status(response).await?;
        collect_event_stream(response, on_event).await.map(Some)
    }

    async fn post(
        &self,
        model: &str,
        action: &str,
        body: &Value,
    ) -> Result<reqwest::Response, ModelError> {
        let mut url = self.runtime_base.clone();
        url.set_path(&format!(
            "/model/{}/{action}",
            sigv4::uri_encode(model, /*keep_slash*/ false)
        ));
        let body = serde_json::to_vec(body)
            .map_err(|error| ModelError::InvalidResponse(error.to_string()))?;
        self.auth
            .send(
                &self.client,
                SignedRequest {
                    method: reqwest::Method::POST,
                    url: &url,
                    headers: &[("content-type", "application/json")],
                    body,
                    region: &self.region,
                },
            )
            .await
    }
}

/// The runtime endpoint and its region: `endpoint` when configured, whose
/// host names the region, else the endpoint of the region the AWS settings
/// select.
pub(crate) fn resolve_endpoint(
    endpoint: Option<Url>,
    env: &AwsEnvironment,
) -> Result<(Url, String), ModelError> {
    match endpoint {
        Some(endpoint) => {
            let region = region_from_endpoint(&endpoint).ok_or_else(|| {
                ModelError::InvalidResponse(
                    "Bedrock endpoint host must be bedrock-runtime.<region>.<domain>".into(),
                )
            })?;
            Ok((endpoint, region))
        }
        None => {
            let region = aws::resolve_region(None, env)?;
            Ok((runtime_url(&region)?, region))
        }
    }
}

/// The Bedrock runtime endpoint of `region`.
pub fn runtime_url(region: &str) -> Result<Url, ModelError> {
    aws::validate_region(region)?;
    Url::parse(&aws::regional_endpoint("bedrock-runtime", region))
        .map_err(|error| ModelError::InvalidResponse(format!("invalid Bedrock endpoint: {error}")))
}

fn region_from_endpoint(endpoint: &Url) -> Option<String> {
    let host = endpoint.host_str()?;
    let rest = host
        .strip_prefix("bedrock-runtime.")
        .or_else(|| host.strip_prefix("bedrock-runtime-fips."))?;
    let region = rest.split('.').next()?;
    aws::validate_region(region).ok()?;
    Some(region.to_owned())
}

/// The Messages body Bedrock takes: no `model` or `stream`, the Bedrock
/// API version, and `beta` as `anthropic_beta`.
pub(crate) fn invoke_body(mut body: Value, beta: Option<&str>) -> Value {
    if let Some(object) = body.as_object_mut() {
        object.remove("model");
        object.remove("stream");
        object.insert(
            "anthropic_version".into(),
            Value::String(BEDROCK_ANTHROPIC_VERSION.into()),
        );
        if let Some(beta) = beta {
            object.insert("anthropic_beta".into(), Value::Array(vec![beta.into()]));
        }
    }
    body
}

/// True for a 403 whose error type is `AccessDeniedException`: the policy
/// allows `InvokeModel` but not the streaming action. Other 403s, such as a
/// bad signature, are errors.
fn streaming_access_denied(response: &reqwest::Response) -> bool {
    response.status() == reqwest::StatusCode::FORBIDDEN
        && error_type(response).is_some_and(|kind| kind.starts_with("AccessDeniedException"))
}

async fn collect_event_stream(
    response: reqwest::Response,
    on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
) -> Result<ModelResponse, ModelError> {
    let mut state = AnthropicSseState::default();
    let mut decoder = event_stream::Decoder::default();
    let mut stream = response.bytes_stream();
    let mut idle_deadline = StreamIdleDeadline::with_timeout(STREAM_IDLE_TIMEOUT);
    while let Some(chunk) = idle_deadline.wait_for(stream.next()).await? {
        decoder.push(&chunk?);
        while let Some(message) = decoder.next_message()? {
            if handle_message(&message, &mut state, on_event)? {
                idle_deadline.record_activity();
            }
        }
    }
    if decoder.has_partial_message() {
        return Err(ModelError::InvalidResponse(
            "Bedrock event stream ended inside a message".into(),
        ));
    }
    state.into_response()
}

#[derive(serde::Deserialize)]
struct Chunk {
    bytes: String,
}

fn handle_message(
    message: &event_stream::Message,
    state: &mut AnthropicSseState,
    on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
) -> Result<bool, ModelError> {
    match message.header(":message-type") {
        Some("event") if message.header(":event-type") == Some("chunk") => {
            let chunk: Chunk = serde_json::from_slice(&message.payload).map_err(|error| {
                ModelError::InvalidResponse(format!("invalid Bedrock stream chunk: {error}"))
            })?;
            let bytes = STANDARD.decode(chunk.bytes).map_err(|error| {
                ModelError::InvalidResponse(format!("invalid Bedrock stream chunk: {error}"))
            })?;
            let data = std::str::from_utf8(&bytes).map_err(|error| {
                ModelError::InvalidResponse(format!("invalid Bedrock stream chunk: {error}"))
            })?;
            handle_anthropic_stream_event(data, state, on_event)
        }
        Some("exception") => Err(stream_exception(message)),
        _ => Ok(false),
    }
}

fn stream_exception(message: &event_stream::Message) -> ModelError {
    let error_type = message
        .header(":exception-type")
        .unwrap_or("exception")
        .to_owned();
    let text = serde_json::from_slice::<Value>(&message.payload)
        .ok()
        .and_then(|value| {
            value
                .get("message")
                .or_else(|| value.get("Message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "Bedrock stream returned an error".into());
    let kind = match error_type.as_str() {
        "throttlingException" => ProviderReportedErrorKind::RateLimit,
        "modelTimeoutException" => ProviderReportedErrorKind::Timeout,
        "internalServerException" | "serviceUnavailableException" | "modelStreamErrorException" => {
            ProviderReportedErrorKind::Unavailable
        }
        _ => ProviderReportedErrorKind::InvalidResponse,
    };
    ModelError::ProviderReported {
        kind,
        error_type,
        message: text,
    }
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
