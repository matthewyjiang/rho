use std::{
    cell::RefCell,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use reqwest::{StatusCode, Url};
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::Value;

#[cfg(test)]
use std::fs;

use crate::{
    auth::github_copilot_token::{
        auth_material_with_store, force_refresh_auth_material_with_store,
        GitHubCopilotAuthMaterial, GitHubCopilotAuthSource,
    },
    credentials::{load_provider_api_key, CredentialError, CredentialResult, CredentialStore},
    model::{registry::missing_credential_error, ModelError, ReasoningCapabilities},
    provider::{self, ProviderAuthKind, ProviderModelRefreshKind},
};

#[cfg(not(test))]
use crate::paths;

#[path = "provider_models/anthropic.rs"]
mod anthropic;
#[cfg(test)]
pub(crate) use anthropic::thinking_mode_from_value as anthropic_thinking_mode_from_value;
pub(crate) use anthropic::{
    cached_thinking_mode as cached_anthropic_thinking_mode, supports_per_message_effort,
    AnthropicThinkingMode, OffThinking,
};
#[path = "provider_models/bedrock.rs"]
pub(crate) mod bedrock;
#[path = "provider_models/google.rs"]
mod google;
pub(crate) use google::{thinking_policy, ThinkingPolicy};
#[path = "provider_models/aliases.rs"]
mod aliases;
#[path = "provider_models/kimi_capabilities.rs"]
mod kimi_capabilities;
#[path = "provider_models/ollama.rs"]
pub(super) mod ollama;
#[path = "provider_models/openai_compatible.rs"]
mod openai_compatible;
#[path = "provider_models/request_auth.rs"]
mod request_auth;
pub(crate) use aliases::canonical_model as canonical_model_for_alias;

/// The id `model` is listed under on `provider`: the listed model an alias
/// names, or `model` itself (canonicalized). Compare ids through this so an
/// alias in config, pins, or the current selection matches its listed row.
pub fn listed_model_id(provider: &str, model: &str) -> String {
    aliases::canonical_model(provider, model)
        .unwrap_or_else(|| canonicalize_cached_model_id(provider, model))
}

pub use openai_compatible::probe_provider_models;
#[path = "provider_models/cli.rs"]
mod cli;
pub use cli::{
    cached_cli_provider_models, cli_provider_refresh_context, provider_models_are_fresh,
    replace_cli_provider_models, CliProviderModel, CliProviderRefreshContext,
};

#[derive(Debug)]
pub(super) struct ProviderModelRecord {
    pub model: ProviderModel,
    pub raw_json: Value,
    /// Other ids the host serves this model under; see [`aliases`].
    pub aliases: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderModel {
    pub provider: String,
    pub model: String,
    pub display_name: String,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub reasoning_capabilities: ReasoningCapabilities,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderModelHealth {
    ReachableWithModels { model_count: usize },
    ReachableWithoutModels,
    Unreachable { error: String },
    InvalidResponse { error: String },
}

/// Endpoint data for provider model discovery.
///
/// Provider-owned protocols use their built-in endpoint policy. OpenAI-compatible discovery
/// requires the application to pass the same resolved API base used for runtime construction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProviderModelEndpoint<'a> {
    #[default]
    ProviderOwned,
    OpenAiCompatible(&'a Url),
    /// AWS Bedrock: the configured region and the AWS profile to sign as.
    /// Either may be unset, leaving it to the AWS environment.
    Bedrock {
        region: Option<&'a str>,
        profile: Option<&'a str>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderModelRefresh {
    pub provider: String,
    pub models: Vec<ProviderModel>,
}

/// The cached row for `model`, or for the listed model it is an alias of.
///
/// An alias keeps the requested id on the returned entry: hosts accept their
/// own aliases, and a floating `-latest` alias must not be silently pinned to
/// whatever dated id it names today.
pub fn cached_provider_model(provider: &str, model: &str) -> Option<ProviderModel> {
    let model = canonicalize_cached_model_id(provider, model);
    let listed_under = |listed: String| {
        cached_provider_model_exact(provider, &listed).map(|mut entry| {
            entry.model = model.clone();
            entry
        })
    };
    cached_provider_model_exact(provider, &model)
        .or_else(|| aliases::canonical_model(provider, &model).and_then(listed_under))
        .or_else(|| {
            // Anthropic dated snapshots reuse the parent alias row for picker
            // levels, freshness, and wire mode so the three paths cannot drift.
            fallback_capability_model(provider, &model)
                .and_then(|parent| listed_under(parent.to_owned()))
        })
}

fn cached_provider_model_exact(provider: &str, model: &str) -> Option<ProviderModel> {
    with_provider_models_cache(|connection| {
        let mut statement = connection
            .prepare_cached(
                "select model, display_name, context_window, max_output_tokens, reasoning_capabilities_json
                 from provider_models where provider = ?1 and model = ?2",
            )
            .ok()?;
        statement
            .query_row(params![cache_key(provider), model], |row| {
                let model: String = row.get(0)?;
                let display_name: String = row.get(1)?;
                let context_window: Option<u64> = row.get(2)?;
                let max_output_tokens: Option<u64> = row.get(3)?;
                let reasoning_capabilities = row
                    .get::<_, Option<String>>(4)?
                    .and_then(|value| serde_json::from_str(&value).ok())
                    .unwrap_or_default();
                let model = provider::provider_descriptor(provider)
                    .map(|descriptor| descriptor.canonicalize_model_id(&model))
                    .unwrap_or(model);
                Ok(ProviderModel {
                    provider: provider.to_string(),
                    model,
                    display_name,
                    context_window,
                    max_output_tokens,
                    reasoning_capabilities,
                })
            })
            .ok()
    })
    .ok()
    .flatten()
}

fn canonicalize_cached_model_id(provider: &str, model: &str) -> String {
    provider::provider_descriptor(provider)
        .map(|descriptor| descriptor.canonicalize_model_id(model))
        .unwrap_or_else(|| model.to_string())
}

/// Exact-id raw_json lookup. Callers that need dated-parent fallback go through
/// [`anthropic::cached_thinking_mode`] / [`cached_provider_model`].
pub(crate) fn cached_provider_model_raw_json(provider: &str, model: &str) -> Option<Value> {
    let model = canonicalize_cached_model_id(provider, model);
    with_provider_models_cache(|connection| {
        let raw: Option<String> = connection
            .query_row(
                "select raw_json from provider_models where provider = ?1 and model = ?2",
                params![cache_key(provider), model],
                |row| row.get(0),
            )
            .ok()?;
        raw.and_then(|value| serde_json::from_str(&value).ok())
    })
    .ok()
    .flatten()
}

/// Replaces the provider's cached rows with one model carrying `raw_json`,
/// through the same write path production refreshes use.
#[cfg(test)]
pub(crate) fn write_cached_provider_model_raw_json_for_tests(
    provider: &str,
    model: &str,
    display_name: &str,
    raw_json: &Value,
) -> Result<(), ModelError> {
    // Derive levels from raw so the helper cannot write a rich blob with
    // Unknown picker levels that drift from the wire path.
    let reasoning_capabilities = anthropic_thinking_mode_from_value(model, raw_json)
        .map(|mode| mode.reasoning_capabilities())
        .unwrap_or(ReasoningCapabilities::Unknown);
    replace_cached_provider_model_records(
        provider,
        &[ProviderModelRecord {
            model: ProviderModel {
                provider: provider.to_string(),
                model: model.to_string(),
                display_name: display_name.to_string(),
                context_window: None,
                max_output_tokens: None,
                reasoning_capabilities,
            },
            raw_json: raw_json.clone(),
            aliases: Vec::new(),
        }],
    )
}

pub(super) fn cache_key(provider: &str) -> &str {
    provider::provider_descriptor(provider)
        .and_then(|d| d.bound_endpoint)
        .map_or(provider, |endpoint| endpoint.cache_key)
}

pub fn cached_provider_models(provider: &str) -> Vec<ProviderModel> {
    with_provider_models_cache(|connection| {
        let Ok(mut statement) = connection.prepare_cached(
            "select model, display_name, context_window, max_output_tokens, reasoning_capabilities_json
             from provider_models where provider = ?1 order by model",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = statement.query_map(params![cache_key(provider)], |row| {
            let model: String = row.get(0)?;
            let display_name: String = row.get(1)?;
            let context_window: Option<u64> = row.get(2)?;
            let max_output_tokens: Option<u64> = row.get(3)?;
            let reasoning_capabilities = row
                .get::<_, Option<String>>(4)?
                .and_then(|value| serde_json::from_str(&value).ok())
                .unwrap_or_default();
            let model = provider::provider_descriptor(provider)
                .map(|descriptor| descriptor.canonicalize_model_id(&model))
                .unwrap_or(model);
            Ok(ProviderModel {
                provider: provider.to_string(),
                model,
                display_name,
                context_window,
                max_output_tokens,
                reasoning_capabilities,
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    })
    .unwrap_or_default()
}

const PROVIDER_MODEL_CACHE_VERSION: i64 = 3;
const PROVIDER_MODEL_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub fn provider_model_capabilities_need_refresh(provider: &str, model: &str) -> bool {
    let capabilities_are_known = match provider {
        "kimi-code" => reasoning_capabilities_are_known as fn(&CachedCapabilityRow) -> bool,
        "ollama" => ollama_capabilities_are_known,
        "anthropic" => anthropic_capabilities_are_known,
        _ => return false,
    };
    let model = canonicalize_cached_model_id(provider, model);
    let Some(row) = resolve_capability_row(provider, &model) else {
        return true;
    };
    row.cache_version < PROVIDER_MODEL_CACHE_VERSION
        || !capabilities_are_known(&row)
        || !row
            .updated_at
            .is_some_and(provider_snapshot_timestamp_is_fresh)
}

/// Exact id, then provider-specific parent alias (Anthropic dated snapshots).
fn resolve_capability_row(provider: &str, model: &str) -> Option<CachedCapabilityRow> {
    cached_capability_row(provider, model).or_else(|| {
        fallback_capability_model(provider, model)
            .and_then(|parent| cached_capability_row(provider, parent))
    })
}

fn fallback_capability_model<'a>(provider: &str, model: &'a str) -> Option<&'a str> {
    match provider {
        "anthropic" => anthropic::dated_parent_model(model),
        _ => None,
    }
}

struct CachedCapabilityRow {
    cache_version: i64,
    reasoning_capabilities_json: Option<String>,
    raw_json: Option<String>,
    updated_at: Option<i64>,
}

fn cached_capability_row(provider: &str, model: &str) -> Option<CachedCapabilityRow> {
    with_provider_models_cache(|connection| {
    connection
        .query_row(
            "select models.cache_version, models.reasoning_capabilities_json, models.raw_json, refresh.updated_at
             from provider_models models
             left join provider_model_refresh refresh on refresh.provider = models.provider
             where models.provider = ?1 and models.model = ?2",
            params![cache_key(provider), model],
            |row| {
                Ok(CachedCapabilityRow {
                    cache_version: row.get(0)?,
                    reasoning_capabilities_json: row.get(1)?,
                    raw_json: row.get(2)?,
                    updated_at: row.get(3)?,
                })
            },
        )
        .ok()
    })
    .ok()
    .flatten()
}

// Native tags may omit `capabilities`, and the OpenAI-compatible fallback
// always writes Unknown. A completed refresh still settles so startup does
// not refetch forever.
fn ollama_capabilities_are_known(_row: &CachedCapabilityRow) -> bool {
    true
}

fn reasoning_capabilities_are_known(row: &CachedCapabilityRow) -> bool {
    row.reasoning_capabilities_json
        .as_deref()
        .and_then(|value| serde_json::from_str::<ReasoningCapabilities>(value).ok())
        .unwrap_or_default()
        .is_known()
}

fn anthropic_capabilities_are_known(row: &CachedCapabilityRow) -> bool {
    anthropic::capabilities_json_is_known(row.raw_json.as_deref())
}

fn provider_snapshot_timestamp_is_fresh(updated_at: i64) -> bool {
    let Ok(max_age) = i64::try_from(PROVIDER_MODEL_MAX_AGE.as_secs()) else {
        return false;
    };
    let Some(now) = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
    else {
        return false;
    };
    updated_at <= now && now - updated_at <= max_age
}

pub async fn refresh_provider_models_with_store(
    provider: &str,
    auth: &str,
    store: &dyn CredentialStore,
    endpoint: ProviderModelEndpoint<'_>,
) -> Result<ProviderModelRefresh, ModelError> {
    PreparedModels::fetch(provider, auth, store, endpoint, /*candidate_key*/ None)
        .await?
        .publish()
}

/// A discovery result kept private while its login is still a draft.
/// Dropping it leaves the active provider's list and aliases unchanged.
#[non_exhaustive]
pub struct PreparedModels {
    provider: &'static provider::ProviderDescriptor,
    records: Vec<ProviderModelRecord>,
}

impl PreparedModels {
    /// Discover on the selected profile, optionally using only the typed key.
    pub async fn fetch(
        provider: &str,
        auth: &str,
        store: &dyn CredentialStore,
        endpoint: ProviderModelEndpoint<'_>,
        candidate_key: Option<&str>,
    ) -> Result<Self, ModelError> {
        let candidate;
        let store = if let Some(key) = candidate_key {
            let profile = provider::resolve_profile(provider, auth)
                .map_err(|error| ModelError::InvalidResponse(error.to_string()))?;
            candidate = CandidateKey {
                descriptor: profile.provider,
                key,
            };
            &candidate as &dyn CredentialStore
        } else {
            store
        };
        let (provider, records) = fetch_model_records(provider, auth, store, endpoint).await?;
        Ok(Self { provider, records })
    }

    /// Publish only after the matching credential and destination have been accepted.
    pub fn publish(self) -> Result<ProviderModelRefresh, ModelError> {
        let Self { provider, records } = self;
        replace_cached_provider_model_records(
            provider
                .bound_endpoint
                .map_or(provider.name, |e| e.cache_key),
            &records,
        )?;
        Ok(ProviderModelRefresh {
            provider: provider.name.to_string(),
            models: records.into_iter().map(|record| record.model).collect(),
        })
    }
}

/// Asks API-key auth profile `auth`'s provider to list its models with `key`
/// in place of a saved credential, so a login can refuse a key the provider
/// rejects before saving it. Nothing is cached or saved. A provider whose
/// model list needs no key accepts any key here.
///
/// Only `key` is asked about: no environment variable stands in for it. A
/// saved key still loses to the provider's environment variable on every
/// request, so check for an override in the environment of whoever will use
/// the key before saving it. A provider whose models Rho does not list fails with
/// [`ModelError::UnsupportedProvider`].
pub async fn check_api_key(
    auth: &str,
    key: &str,
    endpoint: ProviderModelEndpoint<'_>,
) -> Result<(), ModelError> {
    let (descriptor, _) = provider::resolve_auth_mode(auth)
        .ok_or_else(|| ModelError::UnsupportedProvider(auth.to_string()))?;
    let store = CandidateKey { descriptor, key };
    fetch_model_records(descriptor.name, auth, &store, endpoint)
        .await
        .map(drop)
}

/// A read-only store that answers `key` for every API-key account of
/// `descriptor`. Model listing reads the provider's default API-key account,
/// which may not be the checked auth profile's own, so the candidate stands
/// in for each of them. Writes fail, so a check can never save anything.
struct CandidateKey<'a> {
    descriptor: &'static provider::ProviderDescriptor,
    key: &'a str,
}

impl CredentialStore for CandidateKey<'_> {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        let ours = self.descriptor.auth_modes().any(|mode| {
            matches!(mode.auth_kind, ProviderAuthKind::ApiKey { account: own, .. } if own == account)
        });
        Ok(ours.then(|| self.key.to_owned()))
    }

    /// No environment: the candidate is what is checked.
    fn environment_variable(&self, _name: &str) -> Option<String> {
        None
    }

    fn set_secret(&self, _account: &str, _secret: &str) -> CredentialResult<()> {
        Err(CredentialError::StoreUnavailable(
            "checking a key saves nothing".into(),
        ))
    }

    fn delete_secret(&self, _account: &str) -> CredentialResult<bool> {
        Err(CredentialError::StoreUnavailable(
            "checking a key deletes nothing".into(),
        ))
    }
}

/// Lists `provider`'s models through `auth`, returning the canonical
/// provider name with them.
async fn fetch_model_records(
    provider: &str,
    auth: &str,
    store: &dyn CredentialStore,
    endpoint: ProviderModelEndpoint<'_>,
) -> Result<
    (
        &'static provider::ProviderDescriptor,
        Vec<ProviderModelRecord>,
    ),
    ModelError,
> {
    let profile = provider::resolve_profile(provider, auth)
        .map_err(|error| ModelError::InvalidResponse(error.to_string()))?;
    let descriptor = profile.provider;
    let provider = descriptor.name;
    let auth_mode = profile.auth;
    let records = match descriptor.model_refresh {
        Some(ProviderModelRefreshKind::OpenAi) => {
            records_from_models(fetch_openai_models(provider, store).await?)
        }
        Some(ProviderModelRefreshKind::Anthropic) => anthropic::fetch(provider, store).await?,
        Some(ProviderModelRefreshKind::Google) => {
            records_from_models(google::fetch(provider, load_api_key_auth(provider, store)?).await?)
        }
        Some(ProviderModelRefreshKind::GithubCopilot) => {
            records_from_models(fetch_github_copilot_models(provider, store).await?)
        }
        Some(ProviderModelRefreshKind::Ollama) => {
            let api_base = discovery_api_base(descriptor, endpoint)?;
            ollama::fetch(descriptor, auth_mode, api_base, store).await?
        }
        Some(ProviderModelRefreshKind::OpenAiCompatible) => {
            let api_base = discovery_api_base(descriptor, endpoint)?;
            openai_compatible::fetch(descriptor, auth_mode, api_base, store).await?
        }
        Some(ProviderModelRefreshKind::OpenAiCompatiblePaid) => {
            let api_base = discovery_api_base(descriptor, endpoint)?;
            openai_compatible::fetch_paid(descriptor, auth_mode, api_base, store).await?
        }
        Some(ProviderModelRefreshKind::AnthropicCompatible) => {
            let api_base = discovery_api_base(descriptor, endpoint)?;
            anthropic::fetch_compatible(provider, api_base, store).await?
        }
        Some(ProviderModelRefreshKind::Bedrock) => {
            bedrock::fetch(provider, auth_mode, endpoint, store).await?
        }
        None => return Err(ModelError::UnsupportedProvider(provider.to_string())),
    };
    Ok((descriptor, records))
}

fn discovery_api_base<'a>(
    descriptor: &provider::ProviderDescriptor,
    endpoint: ProviderModelEndpoint<'a>,
) -> Result<&'a Url, ModelError> {
    let ProviderModelEndpoint::OpenAiCompatible(api_base) = endpoint else {
        return Err(ModelError::InvalidResponse(format!(
            "provider '{}' requires a resolved API base for model discovery",
            descriptor.name
        )));
    };
    Ok(api_base)
}

fn records_from_models(models: Vec<ProviderModel>) -> Vec<ProviderModelRecord> {
    models
        .into_iter()
        .map(|model| ProviderModelRecord {
            model,
            raw_json: Value::Null,
            aliases: Vec::new(),
        })
        .collect()
}

fn replace_cached_provider_models(
    provider: &str,
    models: &[ProviderModel],
) -> Result<(), ModelError> {
    replace_cached_provider_model_records(provider, &records_from_models(models.to_vec()))
}

fn replace_cached_provider_model_records(
    provider: &str,
    records: &[ProviderModelRecord],
) -> Result<(), ModelError> {
    replace_cached_provider_model_records_with_context(provider, records, None)
}

fn replace_cached_provider_model_records_with_context(
    provider: &str,
    records: &[ProviderModelRecord],
    context_json: Option<&str>,
) -> Result<(), ModelError> {
    with_provider_models_cache(|connection| -> Result<(), ModelError> {
        let tx = connection.transaction().map_err(model_cache_error)?;
        tx.execute(
            "delete from provider_models where provider = ?1",
            params![provider],
        )
        .map_err(model_cache_error)?;
        for record in records {
            let reasoning_capabilities =
                serde_json::to_string(&record.model.reasoning_capabilities).map_err(|error| {
                    ModelError::InvalidResponse(format!(
                        "failed to serialize provider reasoning capabilities: {error}"
                    ))
                })?;
            tx.execute(
                "insert into provider_models (
                    provider, model, display_name, context_window, max_output_tokens,
                    reasoning_capabilities_json, cache_version, raw_json, updated_at
                 ) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, strftime('%s', 'now'))",
                params![
                    provider,
                    record.model.model,
                    record.model.display_name,
                    record.model.context_window,
                    record.model.max_output_tokens,
                    reasoning_capabilities,
                    PROVIDER_MODEL_CACHE_VERSION,
                    record.raw_json.to_string()
                ],
            )
            .map_err(model_cache_error)?;
        }
        aliases::replace_in(&tx, provider, records).map_err(model_cache_error)?;
        tx.execute(
            "insert into provider_model_refresh (provider, updated_at, error, context_json)
             values (?1, strftime('%s', 'now'), null, ?2)
             on conflict(provider) do update set
                updated_at = excluded.updated_at,
                error = null,
                context_json = excluded.context_json",
            params![provider, context_json],
        )
        .map_err(model_cache_error)?;
        tx.commit().map_err(model_cache_error)?;
        Ok(())
    })
    .map_err(model_cache_error)??;
    super::display_name::forget_provider_display_names(provider);
    Ok(())
}

/// Drops `provider`'s cached chat and decision model lists and its refresh
/// record, as if it was never refreshed. Pickers stop listing its models
/// until the next refresh.
///
/// Applications call this for a host the user has not set up, so a list
/// fetched before setup cannot keep showing it.
pub fn forget_provider_models(provider: &str) -> Result<(), ModelError> {
    let provider = cache_key(provider);
    with_provider_models_cache(|connection| -> rusqlite::Result<()> {
        let tx = connection.transaction()?;
        tx.execute(
            "delete from provider_models where provider = ?1",
            params![provider],
        )?;
        tx.execute(
            "delete from provider_model_refresh where provider = ?1",
            params![provider],
        )?;
        aliases::forget_in(&tx, provider)?;
        super::decision_models::forget_in(&tx, provider)?;
        tx.commit()
    })
    .map_err(model_cache_error)?
    .map_err(model_cache_error)?;
    super::display_name::forget_provider_display_names(provider);
    Ok(())
}

async fn fetch_openai_models(
    provider: &str,
    store: &dyn CredentialStore,
) -> Result<Vec<ProviderModel>, ModelError> {
    let key = load_api_key_auth(provider, store)?;
    let response: OpenAiModelsResponse = provider_models_client()?
        .get("https://api.openai.com/v1/models")
        .bearer_auth(key)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut models = response
        .data
        .into_iter()
        .filter(|model| is_supported_openai_model(&model.id))
        .map(|model| ProviderModel {
            provider: provider.to_string(),
            context_window: model.context_window(),
            display_name: model.display_name.unwrap_or_else(|| model.id.clone()),
            model: model.id,
            max_output_tokens: None,
            reasoning_capabilities: ReasoningCapabilities::Unknown,
        })
        .collect::<Vec<_>>();
    models.sort_by(|left, right| left.model.cmp(&right.model));
    models.dedup_by(|left, right| left.model == right.model);
    Ok(models)
}

async fn fetch_github_copilot_models(
    provider: &str,
    store: &dyn CredentialStore,
) -> Result<Vec<ProviderModel>, ModelError> {
    let client = provider_models_client()?;
    let auth = auth_material_with_store(&client, store).await?;
    let response = send_github_copilot_models_request(&client, &auth).await?;
    let response = if response.status() == StatusCode::UNAUTHORIZED
        && auth.source == GitHubCopilotAuthSource::Store
    {
        if let Some(refreshed) = force_refresh_auth_material_with_store(&client, store).await? {
            send_github_copilot_models_request(&client, &refreshed).await?
        } else {
            response
        }
    } else {
        response
    };
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return if status == StatusCode::UNAUTHORIZED {
            Err(crate::model::registry::missing_credentials_error(
                "github-copilot",
            ))
        } else {
            Err(ModelError::HttpStatus {
                status,
                body,
                retry_after: None,
            })
        };
    }
    let value = response.json::<Value>().await?;
    parse_github_copilot_models(provider, &value)
}

async fn send_github_copilot_models_request(
    client: &reqwest::Client,
    auth: &GitHubCopilotAuthMaterial,
) -> Result<reqwest::Response, ModelError> {
    Ok(client
        .get(&auth.models_endpoint)
        .bearer_auth(&auth.token)
        .header("Accept", "application/json")
        .header("User-Agent", crate::rho_user_agent())
        .header("Editor-Version", crate::rho_user_agent())
        .header("Editor-Plugin-Version", crate::rho_user_agent())
        .header("Copilot-Integration-Id", "vscode-chat")
        .send()
        .await?)
}

fn parse_github_copilot_models(
    provider: &str,
    value: &Value,
) -> Result<Vec<ProviderModel>, ModelError> {
    let raw_models = value
        .get("data")
        .or_else(|| value.get("models"))
        .unwrap_or(value)
        .as_array()
        .ok_or_else(|| {
            ModelError::InvalidResponse("GitHub Copilot models response was not an array".into())
        })?;
    let mut models = raw_models
        .iter()
        .filter_map(|value| {
            value.as_str().map(ToOwned::to_owned).or_else(|| {
                value
                    .get("id")
                    .or_else(|| value.get("name"))
                    .and_then(|id| id.as_str())
                    .map(ToOwned::to_owned)
            })
        })
        .filter(|model| !model.trim().is_empty())
        .map(|model| ProviderModel {
            provider: provider.to_string(),
            display_name: model.clone(),
            model,
            context_window: None,
            max_output_tokens: None,
            reasoning_capabilities: ReasoningCapabilities::Unknown,
        })
        .collect::<Vec<_>>();
    models.sort_by(|left, right| left.model.cmp(&right.model));
    models.dedup_by(|left, right| left.model == right.model);
    Ok(models)
}

// Share request authentication without exposing the credential-bearing auth type.
pub(super) async fn authorized_models_get(
    client: &reqwest::Client,
    url: Url,
    mode: provider::AuthMode,
    store: &dyn CredentialStore,
) -> Result<reqwest::RequestBuilder, ModelError> {
    let auth = request_auth::load(mode, store, client).await?;
    request_auth::authorize_get(client, url, &auth)
}

pub(super) fn provider_models_client() -> Result<reqwest::Client, ModelError> {
    Ok(provider_models_client_builder().build()?)
}

fn provider_models_client_builder() -> reqwest::ClientBuilder {
    crate::reqwest_client_builder().timeout(Duration::from_secs(5))
}

fn load_api_key_auth(provider: &str, store: &dyn CredentialStore) -> Result<String, ModelError> {
    let descriptor = provider::provider_descriptor(provider)
        .ok_or_else(|| ModelError::UnsupportedProvider(provider.to_string()))?;
    let ProviderAuthKind::ApiKey {
        env_var,
        missing_message,
        ..
    } = descriptor.default_auth().auth_kind
    else {
        return Err(ModelError::UnsupportedProvider(provider.to_string()));
    };
    if let Some(key) = store.environment_variable(env_var) {
        if !key.trim().is_empty() {
            return Ok(key);
        }
    }
    load_provider_api_key(store, provider)?.ok_or_else(|| missing_credential_error(missing_message))
}

fn is_supported_openai_model(model: &str) -> bool {
    let is_reasoning =
        model.starts_with('o') && model.chars().nth(1).is_some_and(|c| c.is_ascii_digit());
    let is_gpt = model.starts_with("gpt-")
        && !model.contains("realtime")
        && !model.contains("audio")
        && !model.contains("image");
    is_reasoning || is_gpt
}

#[derive(Deserialize)]
struct OpenAiModelsResponse {
    data: Vec<OpenAiModel>,
}

#[derive(Deserialize)]
struct OpenAiModel {
    id: String,
    #[serde(alias = "name")]
    display_name: Option<String>,
    context_length: Option<u64>,
    /// Mistral's name for the context window.
    max_context_length: Option<u64>,
    /// Mistral flags each listed model's capabilities, and lists embedding,
    /// OCR, and moderation models next to chat models.
    capabilities: Option<serde_json::Value>,
    /// Other ids for the same model (Mistral, xAI). Optional so `null` from
    /// other gateways does not fail the whole listing.
    #[serde(default)]
    aliases: Option<Vec<String>>,
    #[serde(flatten)]
    kimi_reasoning: kimi_capabilities::KimiReasoningMetadata,
}

impl OpenAiModel {
    fn context_window(&self) -> Option<u64> {
        self.context_length
            .or(self.max_context_length)
            .filter(|window| *window > 0)
    }

    /// False only when the listing says the model cannot chat or call tools.
    /// Hosts that publish no capability flags keep every model.
    fn serves_tool_chat(&self) -> bool {
        let Some(capabilities) = &self.capabilities else {
            return true;
        };
        ["completion_chat", "function_calling"]
            .iter()
            .all(|flag| capabilities.get(flag).and_then(serde_json::Value::as_bool) != Some(false))
    }
}

pub(super) fn with_provider_models_cache<T>(
    operation: impl FnOnce(&mut Connection) -> T,
) -> rusqlite::Result<T> {
    super::catalog_cache::with_connection(
        provider_models_sqlite_path(),
        super::catalog_cache::Schema::ProviderModels,
        |connection, _state| operation(connection),
    )
}

fn model_cache_error(error: rusqlite::Error) -> ModelError {
    ModelError::InvalidResponse(format!("provider model cache error: {error}"))
}

fn provider_models_sqlite_path() -> PathBuf {
    cache_dir().join("provider-models.sqlite3")
}

fn cache_dir() -> PathBuf {
    if let Some(path) = test_cache_dir() {
        return path;
    }
    #[cfg(test)]
    return default_test_cache_dir();
    #[cfg(not(test))]
    if let Some(path) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(path).join("rho");
    }
    #[cfg(not(test))]
    {
        #[cfg(target_os = "windows")]
        {
            if let Some(path) = std::env::var_os("LOCALAPPDATA") {
                return PathBuf::from(path).join("rho").join("cache");
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(path) = paths::home_dir() {
                return path.join("Library").join("Caches").join("rho");
            }
        }
        if let Some(path) = paths::home_dir() {
            return path.join(".cache").join("rho");
        }
        std::env::temp_dir().join("rho-cache")
    }
}

thread_local! {
    static TEST_CACHE_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

pub(super) fn test_cache_dir() -> Option<PathBuf> {
    TEST_CACHE_DIR.with(|path| path.borrow().clone())
}

/// Per-process cache for tests that do not install their own override.
///
/// The dir outlives every test in the binary, so no `TempDir` guard can own it;
/// an exit hook removes it instead of leaking one dir into `/tmp` per run.
#[cfg(test)]
fn default_test_cache_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    extern "C" fn remove_dir() {
        if let Some(dir) = DIR.get() {
            super::catalog_cache::forget_connection(&dir.join("provider-models.sqlite3"));
            let _ = fs::remove_dir_all(dir);
        }
    }
    DIR.get_or_init(|| {
        // SAFETY: `remove_dir` is a plain extern "C" fn that only touches an initialized static.
        unsafe { libc::atexit(remove_dir) };
        std::env::temp_dir().join(format!(
            "rho-provider-models-default-test-cache-{}",
            std::process::id()
        ))
    })
    .clone()
}

#[doc(hidden)]
pub fn with_provider_models_cache_dir_for_tests<T>(path: PathBuf, f: impl FnOnce() -> T) -> T {
    struct RestoreCacheDir(Option<PathBuf>);
    impl Drop for RestoreCacheDir {
        fn drop(&mut self) {
            super::catalog_cache::forget_connection(&provider_models_sqlite_path());
            TEST_CACHE_DIR.with(|cache_dir| cache_dir.replace(self.0.take()));
        }
    }
    let previous = TEST_CACHE_DIR.with(|cache_dir| cache_dir.replace(Some(path)));
    let _restore = RestoreCacheDir(previous);
    f()
}

#[doc(hidden)]
pub fn set_provider_models_cache_dir_for_tests(path: Option<PathBuf>) {
    if test_cache_dir().is_some() {
        super::catalog_cache::forget_connection(&provider_models_sqlite_path());
    }
    TEST_CACHE_DIR.with(|cache_dir| {
        cache_dir.replace(path);
    });
}

#[doc(hidden)]
pub fn replace_cached_provider_models_for_tests(
    provider: &str,
    models: &[ProviderModel],
) -> Result<(), ModelError> {
    replace_cached_provider_models(provider, models)
}

/// Caches `provider`'s discovered models as `(model, display name, aliases)`,
/// each listed under `model` and answering to its alias ids.
#[doc(hidden)]
pub fn replace_cached_aliased_provider_models_for_tests(
    provider: &str,
    models: &[(&str, &str, &[&str])],
) -> Result<(), ModelError> {
    let records = models
        .iter()
        .map(|(model, display_name, aliases)| ProviderModelRecord {
            model: ProviderModel {
                provider: provider.into(),
                model: (*model).into(),
                display_name: (*display_name).into(),
                context_window: None,
                max_output_tokens: None,
                reasoning_capabilities: ReasoningCapabilities::Unknown,
            },
            raw_json: Value::Null,
            aliases: aliases.iter().map(|alias| (*alias).to_owned()).collect(),
        })
        .collect::<Vec<_>>();
    replace_cached_provider_model_records(provider, &records)
}

#[cfg(test)]
fn unique_test_cache_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("test clock should be after Unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "rho-provider-models-{name}-{}-{nanos}",
        std::process::id()
    ))
}

#[cfg(test)]
#[path = "provider_models_capabilities_tests.rs"]
mod capability_tests;

#[cfg(test)]
#[path = "provider_models/provider_models_tests.rs"]
mod tests;
