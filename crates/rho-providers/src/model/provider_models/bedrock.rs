//! Bedrock model discovery through `ListInferenceProfiles`.
//!
//! Lists the region's system-defined (cross-region) profiles and keeps the
//! active ones that serve an Anthropic model. Their context window, output
//! limit and prices are the models.dev `amazon-bedrock` rows of the same
//! ids. Reasoning levels follow a cached Anthropic Models API row of the
//! Anthropic id a profile serves; without one the model offers none, rather
//! than guess a thinking protocol it may refuse.
//!
//! Application profiles wait for a later change: the request names only the
//! ARN, so which Claude serves it, and its policy, is unknown.

use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;

use super::{ProviderModel, ProviderModelEndpoint, ProviderModelRecord};
use crate::{
    aws::{self, AwsEnvironment},
    credentials::CredentialStore,
    model::{ModelError, ReasoningCapabilities},
    provider::{self, ProviderAuthKind},
    providers::bedrock::{anthropic_model_id, BedrockAuth, SignedRequest, CLAUDE_LIST},
};

const MAX_PAGES: usize = 20;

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
    status: Option<String>,
}

pub(super) async fn fetch(
    provider: &str,
    auth_mode: provider::AuthMode,
    endpoint: ProviderModelEndpoint<'_>,
    store: &dyn CredentialStore,
) -> Result<Vec<ProviderModelRecord>, ModelError> {
    let env = AwsEnvironment::of_store(store);
    let (configured, profile) = match endpoint {
        ProviderModelEndpoint::Bedrock { region, profile } => (region, profile),
        ProviderModelEndpoint::OpenAiCompatible(_) | ProviderModelEndpoint::ProviderOwned => {
            (None, None)
        }
    };
    let region = aws::resolve_region(configured, &env)?;
    let control = Url::parse(&aws::regional_endpoint("bedrock", &region)).map_err(|error| {
        ModelError::InvalidResponse(format!("invalid Bedrock endpoint: {error}"))
    })?;
    let client = client()?;
    let auth = BedrockAuth::select(
        env,
        listing_api_key(auth_mode, store)?,
        profile.map(str::to_owned),
    );
    crate::model::models_dev::ensure_models_dev_catalog().await;

    let mut summaries = Vec::new();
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
            .append_pair("type", "SYSTEM_DEFINED");
        if let Some(token) = &next_token {
            url.query_pairs_mut().append_pair("nextToken", token);
        }
        let response = auth
            .send(
                &client,
                SignedRequest {
                    method: reqwest::Method::GET,
                    url: &url,
                    headers: &[],
                    body: Vec::new(),
                    region: &region,
                },
            )
            .await?;
        let page: ProfilesPage = crate::provider_backend::http_error::error_for_status(response)
            .await?
            .json()
            .await?;
        summaries.extend(page.inference_profile_summaries);
        match page.next_token.filter(|token| !token.is_empty()) {
            Some(token) => next_token = Some(token),
            None => break,
        }
    }
    Ok(records_from_profiles(provider, summaries))
}

/// The listing's client. It follows no redirect: reqwest would send another
/// host the session token, which it does not know to be a credential.
pub(crate) fn client() -> Result<reqwest::Client, ModelError> {
    Ok(super::provider_models_client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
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
    let model = summary.inference_profile_id;
    let anthropic = anthropic_model_id(&model)?;
    // Bedrock has no capabilities API.
    let reasoning_capabilities = super::cached_anthropic_thinking_mode(CLAUDE_LIST, anthropic)
        .map_or(ReasoningCapabilities::NotConfigurable, |mode| {
            mode.reasoning_capabilities()
        });
    Some(ProviderModelRecord {
        model: ProviderModel {
            provider: provider.to_owned(),
            display_name: summary
                .inference_profile_name
                .unwrap_or_else(|| model.clone()),
            // The models.dev `amazon-bedrock` row of the id says.
            context_window: None,
            max_output_tokens: None,
            model,
            reasoning_capabilities,
        },
        raw_json: Value::Null,
        aliases: Vec::new(),
    })
}

#[cfg(test)]
#[path = "bedrock_tests.rs"]
mod tests;
