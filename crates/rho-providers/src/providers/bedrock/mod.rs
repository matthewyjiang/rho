//! Bedrock transport for the Anthropic Messages adapter.
//!
//! Bedrock's runtime serves the Anthropic Messages API itself at
//! `/anthropic/v1/messages`: the same body, `model` being the Bedrock id,
//! and the same JSON or SSE response. So the Anthropic provider builds and
//! reads every request as usual, and this transport only sends it there,
//! signed with SigV4 from the credentials `aws configure export-credentials`
//! prints, or, signed in with a Bedrock API key (saved by `/login`, or in
//! `AWS_BEARER_TOKEN_BEDROCK`), with that key as a bearer token. Credentials
//! Bedrock refuses with a 401 are forgotten, so the next request exports
//! them again.

use std::time::SystemTime;

use url::Url;

use crate::{
    auth::aws_cli,
    aws::{self, sigv4, AwsCliCredentials, AwsCredentials, AwsEnvironment},
    model::ModelError,
};

mod model_id;

pub(crate) use model_id::{anthropic_model_id, CLAUDE_LIST};

/// The Messages API path on the Bedrock runtime.
const MESSAGES_PATH: &str = "/anthropic/v1/messages";
const SIGNING_SERVICE: &str = "bedrock";

/// How requests prove the caller's identity.
pub(crate) enum BedrockAuth {
    SigV4(Box<AwsCliCredentials>),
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
            None => Self::SigV4(Box::new(AwsCliCredentials::new(
                aws_cli::aws_cli(),
                env,
                profile,
            ))),
        }
    }

    /// Which kind it is, for tests and logs; never the secret.
    #[cfg(test)]
    pub(crate) fn is_api_key(&self) -> bool {
        matches!(self, Self::ApiKey(_))
    }

    /// Sends `request` with authentication. A refusal (401 or 403) fails
    /// with its status alone: Bedrock may quote the signed request in the
    /// body, which would reach the host's log. After a 401, as for expired
    /// or rotated keys, SigV4 credentials are forgotten, so the next request
    /// exports them again.
    pub(crate) async fn send(
        &self,
        client: &reqwest::Client,
        request: SignedRequest<'_>,
    ) -> Result<reqwest::Response, ModelError> {
        let response = match self {
            Self::ApiKey(key) => {
                let bearer = [("authorization", format!("Bearer {key}"))];
                send_with(client, request, &bearer).await?
            }
            Self::SigV4(source) => {
                let credentials = source.credentials().await?;
                let signature = sign(&request, &credentials);
                let response = send_with(client, request, &signature).await?;
                if response.status() == reqwest::StatusCode::UNAUTHORIZED {
                    source.forget();
                }
                response
            }
        };
        match response.status() {
            status @ (reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN) => {
                Err(ModelError::HttpStatus {
                    status,
                    body: String::new(),
                    retry_after: None,
                })
            }
            _ => Ok(response),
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
    request: SignedRequest<'_>,
    auth_headers: &[(&'static str, String)],
) -> Result<reqwest::Response, ModelError> {
    let mut builder = client.request(request.method, request.url.clone());
    for (name, value) in request.headers {
        builder = builder.header(*name, *value);
    }
    for (name, value) in auth_headers {
        builder = builder.header(*name, value);
    }
    if !request.body.is_empty() {
        builder = builder.body(request.body);
    }
    Ok(builder.send().await?)
}

/// Where Bedrock requests go and how they are signed.
pub(crate) struct BedrockTransport {
    client: reqwest::Client,
    runtime_base: Url,
    region: String,
    auth: BedrockAuth,
}

impl BedrockTransport {
    /// `region` is the configured one; without it the region comes from
    /// `AWS_REGION` or `AWS_DEFAULT_REGION` in `env`.
    pub(crate) fn new(
        client: reqwest::Client,
        region: Option<&str>,
        env: &AwsEnvironment,
        auth: BedrockAuth,
    ) -> Result<Self, ModelError> {
        let region = aws::resolve_region(region, env)?;
        Ok(Self {
            auth,
            client,
            runtime_base: runtime_url(&region)?,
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

/// The Bedrock runtime endpoint of `region`.
pub fn runtime_url(region: &str) -> Result<Url, ModelError> {
    aws::validate_region(region)?;
    Url::parse(&aws::regional_endpoint("bedrock-runtime", region))
        .map_err(|error| ModelError::InvalidResponse(format!("invalid Bedrock endpoint: {error}")))
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
