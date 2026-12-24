//! Bedrock model discovery through `ListInferenceProfiles`.
//!
//! Lists the region's system-defined (cross-region) profiles and the
//! account's application profiles, and keeps the active ones that serve an
//! Anthropic model. Context window and output limit come from the models.dev
//! row of the Anthropic id a profile serves, and reasoning levels from a
//! cached Anthropic Models API row when there is one.

use std::time::Duration;

use reqwest::{StatusCode, Url};
use serde::Deserialize;
use serde_json::Value;

use super::{ProviderModel, ProviderModelEndpoint, ProviderModelRecord};
use crate::{
    aws::{self, AwsEnvironment},
    credentials::CredentialStore,
    model::{ModelError, ReasoningCapabilities},
    provider::{self, ProviderAuthKind},
    providers::bedrock::{anthropic_model_id, resolve_endpoint, BedrockAuth, SignedRequest},
};

const MAX_PAGES: usize = 20;
/// Attempts per page while Bedrock answers that the caller is throttled.
const MAX_ATTEMPTS: u32 = 4;
const PROFILE_TYPES: [&str; 2] = ["SYSTEM_DEFINED", "APPLICATION"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfilesPage {
    #[serde(default)]
    inference_profile_summaries: Vec<ProfileSummary>,
    next_token: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProfileSummary {
    inference_profile_id: String,
    inference_profile_name: Option<String>,
    inference_profile_arn: Option<String>,
    #[serde(default)]
    models: Vec<ProfileModel>,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileModel {
    model_arn: Option<String>,
}

pub(super) async fn fetch(
    provider: &str,
    auth_mode: provider::AuthMode,
    endpoint: ProviderModelEndpoint<'_>,
    store: &dyn CredentialStore,
) -> Result<Vec<ProviderModelRecord>, ModelError> {
    let env = AwsEnvironment::read(|name| store.environment_variable(name));
    let (configured, profile) = match endpoint {
        ProviderModelEndpoint::Bedrock { runtime, profile } => (runtime.cloned(), profile),
        ProviderModelEndpoint::OpenAiCompatible(url) => (Some(url.clone()), None),
        ProviderModelEndpoint::ProviderOwned => (None, None),
    };
    let (_, region) = resolve_endpoint(configured, &env)?;
    let control = Url::parse(&aws::regional_endpoint("bedrock", &region)).map_err(|error| {
        ModelError::InvalidResponse(format!("invalid Bedrock endpoint: {error}"))
    })?;
    let client = super::provider_models_client()?;
    let auth = BedrockAuth::select(
        env,
        listing_api_key(auth_mode, store)?,
        profile.map(str::to_owned),
    );
    crate::model::models_dev::ensure_models_dev_catalog().await;

    let mut summaries = Vec::new();
    for kind in PROFILE_TYPES {
        let mut next_token = None::<String>;
        for page in 0.. {
            if page == MAX_PAGES {
                return Err(ModelError::InvalidResponse(format!(
                    "Bedrock listed more than {MAX_PAGES} pages of inference profiles"
                )));
            }
            let mut url = control.clone();
            url.set_path("/inference-profiles");
            url.query_pairs_mut()
                .append_pair("maxResults", "1000")
                .append_pair("typeEquals", kind);
            if let Some(token) = &next_token {
                url.query_pairs_mut().append_pair("nextToken", token);
            }
            let page: ProfilesPage = get_with_retry(&client, &auth, &url, &region)
                .await?
                .json()
                .await?;
            summaries.extend(page.inference_profile_summaries);
            match page.next_token.filter(|token| !token.is_empty()) {
                Some(token) => next_token = Some(token),
                None => break,
            }
        }
    }
    Ok(records_from_profiles(provider, summaries))
}

/// The Bedrock API key the listing sends, for the API-key mode: its
/// variable, else the saved key. `None` for an AWS login, which signs.
pub(super) fn listing_api_key(
    auth_mode: provider::AuthMode,
    store: &dyn CredentialStore,
) -> Result<Option<String>, ModelError> {
    match auth_mode.auth_kind {
        ProviderAuthKind::ApiKey { .. } => Ok(Some(
            crate::auth::provider_credentials::load_api_key_for_mode(auth_mode.auth_kind, store)?,
        )),
        _ => Ok(None),
    }
}

async fn get_with_retry(
    client: &reqwest::Client,
    auth: &BedrockAuth,
    url: &Url,
    region: &str,
) -> Result<reqwest::Response, ModelError> {
    let mut attempt = 0;
    loop {
        let response = auth
            .send(
                client,
                SignedRequest {
                    method: reqwest::Method::GET,
                    url,
                    headers: &[],
                    body: Vec::new(),
                    region,
                },
            )
            .await?;
        let retry_after =
            crate::provider_backend::http_error::parse_retry_after(response.headers());
        attempt += 1;
        match throttle_delay(attempt, throttled(&response), retry_after) {
            Some(delay) => tokio::time::sleep(delay).await,
            None => return crate::provider_backend::http_error::error_for_status(response).await,
        }
    }
}

fn throttled(response: &reqwest::Response) -> bool {
    response.status() == StatusCode::TOO_MANY_REQUESTS
        || response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|kind| kind.starts_with("ThrottlingException"))
}

/// How long to wait before attempt `attempt + 1` of a throttled page, or
/// `None` to stop: the page was not throttled, or the attempts ran out.
/// Waits 1, 2, then 4 seconds unless `Retry-After` says otherwise.
pub(super) fn throttle_delay(
    attempt: u32,
    throttled: bool,
    retry_after: Option<Duration>,
) -> Option<Duration> {
    if !throttled || attempt >= MAX_ATTEMPTS {
        return None;
    }
    let backoff = Duration::from_secs(1 << (attempt - 1).min(3));
    Some(retry_after.unwrap_or(backoff).min(Duration::from_secs(20)))
}

/// One record per active profile that serves an Anthropic model, sorted by
/// id.
pub(super) fn records_from_profiles(
    provider: &str,
    summaries: Vec<ProfileSummary>,
) -> Vec<ProviderModelRecord> {
    let mut records: Vec<ProviderModelRecord> = summaries
        .into_iter()
        .filter(|summary| {
            summary
                .status
                .as_deref()
                .is_none_or(|status| status == "ACTIVE")
        })
        .filter_map(|summary| record(provider, summary))
        .collect();
    records.sort_by(|left, right| left.model.model.cmp(&right.model.model));
    records.dedup_by(|left, right| left.model.model == right.model.model);
    records
}

fn record(provider: &str, summary: ProfileSummary) -> Option<ProviderModelRecord> {
    let application = summary.kind.as_deref() == Some("APPLICATION");
    // An application profile is invoked by its ARN; its id is opaque.
    let model = match (application, &summary.inference_profile_arn) {
        (true, Some(arn)) => arn.clone(),
        _ => summary.inference_profile_id.clone(),
    };
    let anthropic = anthropic_model_id(&summary.inference_profile_id)
        .map(str::to_owned)
        .or_else(|| {
            summary
                .models
                .iter()
                .filter_map(|model| model.model_arn.as_deref())
                .find_map(anthropic_model_id)
                .map(str::to_owned)
        })?;
    let metadata = anthropic_metadata(&anthropic);
    let reasoning_capabilities = super::cached_anthropic_thinking_mode(&anthropic)
        .map_or(ReasoningCapabilities::Unknown, |mode| {
            mode.reasoning_capabilities()
        });
    Some(ProviderModelRecord {
        model: ProviderModel {
            provider: provider.to_owned(),
            display_name: summary
                .inference_profile_name
                .unwrap_or_else(|| model.clone()),
            context_window: metadata.as_ref().and_then(|metadata| {
                metadata
                    .effective_context_window
                    .or(metadata.advertised_context_window)
            }),
            max_output_tokens: metadata.and_then(|metadata| metadata.max_output_tokens),
            model,
            reasoning_capabilities,
        },
        raw_json: Value::Null,
        aliases: Vec::new(),
    })
}

/// The models.dev row of an Anthropic id, or of its undated parent.
fn anthropic_metadata(model: &str) -> Option<crate::model::models_dev::ModelMetadata> {
    let lookup = crate::model::models_dev::cached_model_metadata;
    lookup("anthropic", model).or_else(|| {
        super::anthropic_dated_parent_model(model).and_then(|parent| lookup("anthropic", parent))
    })
}

#[cfg(test)]
#[path = "bedrock_tests.rs"]
mod tests;
