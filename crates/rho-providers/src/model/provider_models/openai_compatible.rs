use reqwest::{StatusCode, Url};

use crate::{
    auth::account_token::renew_refused,
    credentials::CredentialStore,
    model::{models_dev, ModelError, ReasoningCapabilities},
    provider::{self, ProviderAuthKind, ProviderModelRefreshKind},
    provider_backend::http_error,
};

use super::{
    aliases::{self, ListedModel},
    request_auth::ModelRequestAuth,
    OpenAiModel, OpenAiModelsResponse, ProviderModel, ProviderModelHealth, ProviderModelRecord,
};

pub async fn probe_provider_models(
    provider: &str,
    api_base: &Url,
    store: &dyn CredentialStore,
) -> ProviderModelHealth {
    let Some(descriptor) = provider::provider_descriptor(provider) else {
        return ProviderModelHealth::InvalidResponse {
            error: ModelError::UnsupportedProvider(provider.into()).to_string(),
        };
    };
    if !descriptor
        .model_refresh
        .is_some_and(ProviderModelRefreshKind::probes_openai_compatible_models)
    {
        return ProviderModelHealth::InvalidResponse {
            error: format!("provider '{provider}' does not use OpenAI-compatible model discovery"),
        };
    }
    match fetch(
        descriptor,
        descriptor.discovery_auth(store),
        api_base,
        store,
    )
    .await
    {
        Ok(models) if models.is_empty() => ProviderModelHealth::ReachableWithoutModels,
        Ok(models) => ProviderModelHealth::ReachableWithModels {
            model_count: models.len(),
        },
        Err(ModelError::Request(error)) if error.is_connect() || error.is_timeout() => {
            ProviderModelHealth::Unreachable {
                error: error.to_string(),
            }
        }
        Err(error) => ProviderModelHealth::InvalidResponse {
            error: error.to_string(),
        },
    }
}

pub(super) async fn fetch(
    descriptor: &provider::ProviderDescriptor,
    auth: provider::AuthMode,
    api_base: &Url,
    store: &dyn CredentialStore,
) -> Result<Vec<ProviderModelRecord>, ModelError> {
    let client = descriptor
        .endpoint_client(super::provider_models_client_builder(), Some(api_base))?
        .build()?;
    let ask = |auth: ModelRequestAuth| {
        let client = &client;
        async move {
            let token_base = match &auth {
                ModelRequestAuth::Account(token) => token.api_base.as_deref(),
                _ => None,
            };
            let base = provider::request_base(descriptor.name, api_base.as_str(), token_base);
            let url =
                Url::parse(&format!("{}/models", base.trim_end_matches('/'))).map_err(|error| {
                    ModelError::InvalidResponse(format!("invalid models URL: {error}"))
                })?;
            let request = super::request_auth::authorize_get(client, url, &auth)?;
            let headers = provider::request_headers(descriptor.name);
            Ok::<_, ModelError>(request.headers(headers).send().await?)
        }
    };
    let request_auth = super::request_auth::load(auth, store, &client).await?;
    let mut response = ask(request_auth.clone()).await?;
    if response.status() == StatusCode::UNAUTHORIZED {
        let renewed = match (&request_auth, auth.auth_kind) {
            (ModelRequestAuth::Command(command, issued), _) => Some(ModelRequestAuth::Command(
                command.clone(),
                command.refresh(issued).await?,
            )),
            (ModelRequestAuth::Account(token), ProviderAuthKind::Account(sign_in)) => {
                renew_refused(&client, store, sign_in, token)
                    .await?
                    .map(ModelRequestAuth::Account)
            }
            _ => None,
        };
        if let Some(renewed) = renewed {
            response = ask(renewed).await?;
        }
    }
    let response = http_error::error_for_status(response).await?;
    let response: OpenAiModelsResponse = response.json().await.map_err(|error| {
        ModelError::InvalidResponse(format!(
            "invalid OpenAI-compatible models response: {error}"
        ))
    })?;
    let listed = response
        .data
        .into_iter()
        .filter(OpenAiModel::serves_tool_chat)
        .map(|model| {
            let model_id = descriptor.canonicalize_model_id(&model.id);
            ListedModel {
                model: ProviderModel {
                    provider: descriptor.name.into(),
                    context_window: model.context_window(),
                    display_name: model.display_name.unwrap_or_else(|| model_id.clone()),
                    model: model_id,
                    max_output_tokens: None,
                    reasoning_capabilities: ReasoningCapabilities::Unknown,
                },
                aliases: model
                    .aliases
                    .iter()
                    .flatten()
                    .map(|alias| descriptor.canonicalize_model_id(alias))
                    .collect(),
            }
        })
        .collect::<Vec<_>>();
    // Picking which alias to keep reads models.dev, so only wait for it when
    // the host published aliases.
    if listed.iter().any(|entry| !entry.aliases.is_empty()) {
        models_dev::ensure_models_dev_catalog().await;
    }
    let mut models = aliases::collapse(listed, |model| {
        models_dev::has_catalog_row(descriptor.name, model)
    });
    // `collapse` merges entries that share an id, so no duplicates remain.
    models.sort_by(|left, right| left.model.model.cmp(&right.model.model));
    Ok(models)
}

/// [`fetch`] minus models that models.dev prices at $0 for input and output.
///
/// See [`ProviderModelRefreshKind::OpenAiCompatiblePaid`]. A model without a
/// catalog row (cold cache, offline, or newer than models.dev) stays listed.
pub(super) async fn fetch_paid(
    descriptor: &provider::ProviderDescriptor,
    auth: provider::AuthMode,
    api_base: &Url,
    store: &dyn CredentialStore,
) -> Result<Vec<ProviderModelRecord>, ModelError> {
    let mut models = fetch(descriptor, auth, api_base, store).await?;
    models_dev::ensure_models_dev_catalog().await;
    models.retain(|ProviderModelRecord { model, .. }| {
        !models_dev::cached_model_metadata(descriptor.name, &model.model)
            .and_then(|metadata| metadata.cost_default)
            .is_some_and(|cost| {
                cost.input_micros_per_m == Some(0) && cost.output_micros_per_m == Some(0)
            })
    });
    Ok(models)
}

#[cfg(test)]
#[path = "openai_compatible_tests.rs"]
mod tests;
