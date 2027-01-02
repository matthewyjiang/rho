//! Native Ollama `/api/tags` + `/api/show` discovery.
//!
//! Ollama's OpenAI-compatible `/v1/models` only returns ids. The native
//! endpoints supply context length and thinking capability.

use reqwest::Url;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{
    credentials::CredentialStore,
    model::{ModelError, ReasoningCapabilities, ReasoningLevelSet},
    provider,
};

use super::{provider_models_client, ProviderModel};

/// Upper bound on `/api/show` calls during one refresh so a host with many
/// incomplete tags rows cannot stall startup.
const MAX_SHOW_LOOKUPS: usize = 16;

#[derive(Debug, Deserialize)]
struct OllamaTagsResponse {
    #[serde(default)]
    models: Vec<OllamaTagModel>,
}

#[derive(Debug, Deserialize)]
struct OllamaTagModel {
    name: String,
    #[serde(default)]
    details: OllamaModelDetails,
    capabilities: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct OllamaModelDetails {
    context_length: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct OllamaShowResponse {
    #[serde(default)]
    details: OllamaModelDetails,
    capabilities: Option<Vec<String>>,
    model_info: Option<Map<String, Value>>,
}

/// Strips a trailing `/v1` segment so `http://host:11434/v1` becomes the
/// native root `http://host:11434/`. Bases that are not `/v1`-suffixed skip
/// native discovery.
pub(in crate::model) fn native_root(api_base: &Url) -> Option<Url> {
    let mut root = api_base.clone();
    root.set_query(None);
    root.set_fragment(None);
    let segments = root
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    if segments.last().copied() != Some("v1") {
        return None;
    }
    let path = if segments.len() == 1 {
        "/".to_string()
    } else {
        format!("/{}/", segments[..segments.len() - 1].join("/"))
    };
    root.set_path(&path);
    Some(root)
}

fn reasoning_capabilities_from(
    descriptor: &provider::ProviderDescriptor,
    capabilities: Option<&[String]>,
) -> ReasoningCapabilities {
    let Some(capabilities) = capabilities else {
        return ReasoningCapabilities::Unknown;
    };
    if capabilities
        .iter()
        .any(|capability| capability == "thinking")
    {
        let levels = descriptor.unknown_levels();
        levels.map_or(ReasoningCapabilities::Unknown, |levels| {
            ReasoningCapabilities::Levels(ReasoningLevelSet::new(levels))
        })
    } else {
        ReasoningCapabilities::NotConfigurable
    }
}

/// Known capabilities must include completion to expose a chat model. Rows
/// without capabilities stay; older servers may not report the field.
fn is_chat_model(capabilities: Option<&[String]>) -> bool {
    capabilities.is_none_or(|capabilities| {
        capabilities
            .iter()
            .any(|capability| capability == "completion")
    })
}

fn context_length_from_show(response: &OllamaShowResponse) -> Option<u64> {
    if let Some(info) = &response.model_info {
        for (key, value) in info {
            if key.ends_with(".context_length") {
                if let Some(window) = json_u64(value).filter(|window| *window > 0) {
                    return Some(window);
                }
            }
        }
    }
    response.details.context_length.filter(|window| *window > 0)
}

fn json_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|n| u64::try_from(n).ok()))
}

pub(super) async fn fetch(
    descriptor: &provider::ProviderDescriptor,
    auth: provider::AuthMode,
    api_base: &Url,
    store: &dyn CredentialStore,
) -> Result<Vec<super::ProviderModelRecord>, ModelError> {
    let Some(root) = native_root(api_base) else {
        return super::openai_compatible::fetch(descriptor, auth, api_base, store).await;
    };
    let client = provider_models_client()?;
    let request_auth = super::request_auth::load(auth, store, &client).await?;
    match fetch_tags(&client, &root, &request_auth).await {
        Ok(models) => Ok(super::records_from_models(
            hydrate_models(descriptor, &client, &root, &request_auth, models).await,
        )),
        Err(_) => super::openai_compatible::fetch(descriptor, auth, api_base, store).await,
    }
}

async fn fetch_tags(
    client: &reqwest::Client,
    root: &Url,
    auth: &super::request_auth::ModelRequestAuth,
) -> Result<Vec<OllamaTagModel>, ModelError> {
    let url = root.join("api/tags").map_err(|error| {
        ModelError::InvalidResponse(format!("invalid Ollama tags URL: {error}"))
    })?;
    let response = super::request_auth::authorize_get(client, url, auth)?
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(ModelError::InvalidResponse(format!(
            "Ollama /api/tags returned {}",
            response.status()
        )));
    }
    let response: OllamaTagsResponse = response.json().await.map_err(|error| {
        ModelError::InvalidResponse(format!("invalid Ollama /api/tags response: {error}"))
    })?;
    Ok(response.models)
}

async fn hydrate_models(
    descriptor: &provider::ProviderDescriptor,
    client: &reqwest::Client,
    root: &Url,
    auth: &super::request_auth::ModelRequestAuth,
    models: Vec<OllamaTagModel>,
) -> Vec<ProviderModel> {
    let mut show_budget = MAX_SHOW_LOOKUPS;
    let lookups = models.into_iter().map(|model| {
        let name = model.name.trim().to_string();
        let skip = name.is_empty() || !is_chat_model(model.capabilities.as_deref());
        let needs_show = !skip
            && (model
                .details
                .context_length
                .filter(|window| *window > 0)
                .is_none()
                || model.capabilities.is_none());
        let should_show = needs_show && show_budget > 0;
        if should_show {
            show_budget -= 1;
        }
        let auth = auth.clone();
        let client = client.clone();
        async move {
            if skip {
                return None;
            }
            let mut capabilities = model.capabilities;
            let mut context_window = model.details.context_length.filter(|window| *window > 0);
            if should_show {
                if let Some(shown) = fetch_show(&client, root, &name, &auth).await {
                    context_window = context_length_from_show(&shown).or(context_window);
                    if shown.capabilities.is_some() {
                        capabilities = shown.capabilities;
                    }
                }
            }
            chat_provider_model(descriptor, &name, context_window, capabilities.as_deref())
        }
    });
    let mut complete = futures_util::future::join_all(lookups)
        .await
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    complete.sort_by(|left, right| left.model.cmp(&right.model));
    complete.dedup_by(|left, right| left.model == right.model);
    complete
}

fn chat_provider_model(
    descriptor: &provider::ProviderDescriptor,
    name: &str,
    context_window: Option<u64>,
    capabilities: Option<&[String]>,
) -> Option<ProviderModel> {
    let name = name.trim();
    if name.is_empty() || !is_chat_model(capabilities) {
        return None;
    }
    Some(ProviderModel {
        provider: descriptor.name.into(),
        display_name: name.to_string(),
        context_window,
        max_output_tokens: None,
        model: name.to_string(),
        reasoning_capabilities: reasoning_capabilities_from(descriptor, capabilities),
    })
}

async fn fetch_show(
    client: &reqwest::Client,
    root: &Url,
    model: &str,
    auth: &super::request_auth::ModelRequestAuth,
) -> Option<OllamaShowResponse> {
    let url = root.join("api/show").ok()?;
    let response = super::request_auth::authorize_post(client, url, auth)
        .ok()?
        .json(&json!({ "model": model }))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json().await.ok()
}

#[cfg(test)]
#[path = "ollama_tests.rs"]
mod tests;
