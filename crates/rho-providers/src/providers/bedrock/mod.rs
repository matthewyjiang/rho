//! Bedrock transport for the Anthropic Messages adapter.
//!
//! Bedrock's runtime serves the Anthropic Messages API itself at
//! `/anthropic/v1/messages`: the same body, `model` being the Bedrock id,
//! and the same JSON or SSE response. So the Anthropic provider builds and
//! reads every request as usual, and this transport only sends it there,
//! signed with SigV4 from the credentials `aws configure export-credentials`
//! prints, or, signed in with a Bedrock API key (saved by `/login`, or in
//! `AWS_BEARER_TOKEN_BEDROCK`), with that key as a bearer token. A request
//! refused for expired or invalid credentials is signed again once with a
//! fresh export.

use std::time::SystemTime;

use url::Url;

use crate::{
    aws::{self, sigv4, AwsCliCredentials, AwsCredentials, AwsEnvironment},
    model::ModelError,
};

mod model_id;

pub(crate) use model_id::anthropic_model_id;

/// The Messages API path on the Bedrock runtime.
const MESSAGES_PATH: &str = "/anthropic/v1/messages";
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
    /// `api_key` when the session signed in with a Bedrock API key, else
    /// credentials the AWS CLI exports with `env` for `profile` (or the
    /// profile the environment selects). The auth mode decides, not the
    /// environment: an AWS login signs with SigV4 even when
    /// `AWS_BEARER_TOKEN_BEDROCK` is set.
    pub(crate) fn select(
        env: AwsEnvironment,
        api_key: Option<String>,
        profile: Option<String>,
    ) -> Self {
        match api_key {
            Some(key) => Self::ApiKey(key),
            None => Self::SigV4(AwsCliCredentials::new(env, profile)),
        }
    }

    /// Which kind it is, for tests and logs; never the secret.
    #[cfg(test)]
    pub(crate) fn is_api_key(&self) -> bool {
        matches!(self, Self::ApiKey(_))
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
}

impl BedrockTransport {
    /// `endpoint` is the configured runtime endpoint, whose host names the
    /// region (`bedrock-runtime.{region}.…`). Without one, the region comes
    /// from `AWS_REGION` or `AWS_DEFAULT_REGION` in `env`.
    pub(crate) fn new(
        client: reqwest::Client,
        endpoint: Option<Url>,
        env: &AwsEnvironment,
        auth: BedrockAuth,
    ) -> Result<Self, ModelError> {
        let (runtime_base, region) = resolve_endpoint(endpoint, env)?;
        Ok(Self {
            auth,
            client,
            runtime_base,
            region,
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
        }
    }

    /// Posts a Messages request `body`, already JSON, with the
    /// `anthropic-version` header and `beta` as `anthropic-beta`. The
    /// response is the Messages API's: JSON, or SSE when `body` streams.
    pub(crate) async fn messages(
        &self,
        body: Vec<u8>,
        version: &str,
        beta: Option<&str>,
    ) -> Result<reqwest::Response, ModelError> {
        let mut url = self.runtime_base.clone();
        url.set_path(MESSAGES_PATH);
        let mut headers = vec![
            ("anthropic-version", version),
            ("content-type", "application/json"),
        ];
        if let Some(beta) = beta {
            headers.insert(0, ("anthropic-beta", beta));
        }
        self.auth
            .send(
                &self.client,
                SignedRequest {
                    method: reqwest::Method::POST,
                    url: &url,
                    headers: &headers,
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

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
