use std::{cell::RefCell, collections::HashSet, path::PathBuf, time::Duration};

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::Value;

use crate::{
    model::{provider_models, ReasoningCapabilities},
    provider::{CatalogLookupMode, CatalogReasoningPolicy},
    reasoning::ReasoningLevel,
};

#[path = "models_dev_cliproxyapi.rs"]
mod cliproxyapi;
#[path = "models_dev_document.rs"]
mod document;
#[path = "models_dev_hydrate.rs"]
mod hydrate;
#[path = "models_dev_overrides.rs"]
mod overrides;
#[path = "models_dev_prices.rs"]
mod prices;
pub use prices::CachedPrices;
#[path = "models_dev_sdk.rs"]
mod sdk;
pub use hydrate::{
    ensure_models_dev_catalog, force_refresh_models_dev_catalog, prefetch_model_metadata,
};

/// Holds the catalog hydrate mutex so tests can prove a caller does not await it.
#[doc(hidden)]
pub fn catalog_hydrate_lock_for_tests() -> &'static tokio::sync::Mutex<()> {
    hydrate::catalog_hydrate_lock_for_parent()
}
pub use sdk::CatalogSdkAdapter;

/// Catalog facts for one model, resolved from the models.dev cache row plus
/// built-in and `models.toml` overrides.
///
/// Non-exhaustive: the catalog gains fields in minor releases. Outside this
/// crate, start from [`ModelMetadata::default`] and set the public fields.
///
/// Serialized as the models.dev cache row, so field names are on-disk keys.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ModelMetadata {
    /// Catalog name for people, such as `GPT-5.6 Sol`. Absent when the catalog
    /// has no name for the model; callers then show the model id alone rather
    /// than inventing a name from it.
    #[serde(default)]
    pub display_name: Option<String>,
    pub advertised_context_window: Option<u64>,
    pub effective_context_window: Option<u64>,
    pub usable_context_window: Option<u64>,
    pub long_context_threshold: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub cost_default: Option<ModelCost>,
    pub cost_long_context: Option<ModelCost>,
    pub supported_reasoning_levels: Option<Vec<ReasoningLevel>>,
    #[serde(default)]
    pub reasoning_off_behavior: ReasoningOffBehavior,
    /// Whether the resolved capability itself is exact. This is intentionally
    /// separate from metadata completeness because some provider policies
    /// resolve complete catalog data to `Unknown`.
    #[serde(default)]
    pub reasoning_capabilities_known: bool,
    /// True once the catalog reasoning fields have been fully parsed and the
    /// provider policy has been applied. A complete row may intentionally have
    /// unknown capabilities.
    #[serde(default)]
    pub reasoning_metadata_complete: bool,
    /// Resolved models.dev AI SDK package (`npm` or `provider.npm`).
    #[serde(default)]
    pub sdk_package: Option<String>,
    /// Image input support, from models.dev `modalities.input` or a
    /// `models.toml` `image_input` value.
    #[serde(default)]
    pub image_input: ImageInput,
    /// Whether [`Self::supported_reasoning_levels`] are named efforts or a
    /// binary on/off toggle.
    #[serde(default)]
    pub reasoning_control: ReasoningControl,
}

/// Image input support for one model, read from [`ModelMetadata::image_input`].
///
/// `Unknown` means no catalog row or override said either way. Request
/// shaping treats it like `Supported` so uncatalogued hosts keep today's
/// behavior; only an explicit `Unsupported` strips images.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageInput {
    #[default]
    Unknown,
    Supported,
    Unsupported,
}

/// Whether catalog reasoning levels represent named effort or a binary toggle.
///
/// `Toggle` rows advertise only on/off, so wire encoders send the toggle
/// rather than serializing the picker's `Max` as an effort value.
/// Non-exhaustive: new controls land in minor releases.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReasoningControl {
    #[default]
    Effort,
    Toggle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningOffBehavior {
    #[default]
    Omit,
    EffortNone,
}

impl ModelMetadata {
    pub fn display_context_window(&self) -> Option<u64> {
        self.usable_context_window
            .or(self.effective_context_window)
            .or(self.advertised_context_window)
    }

    pub fn cost_for_input_tokens(&self, input_tokens: u64) -> Option<ModelCost> {
        if self
            .long_context_threshold
            .is_some_and(|threshold| input_tokens > threshold)
        {
            self.cost_long_context.or(self.cost_default)
        } else {
            self.cost_default
        }
    }

    pub fn reasoning_capabilities(&self) -> ReasoningCapabilities {
        ReasoningCapabilities::from_metadata(
            self.supported_reasoning_levels.clone(),
            self.reasoning_capabilities_known,
        )
    }

    pub fn reasoning_effort(&self, reasoning: ReasoningLevel) -> Option<&'static str> {
        match (reasoning, self.reasoning_off_behavior) {
            (ReasoningLevel::Off, ReasoningOffBehavior::Omit) => None,
            (ReasoningLevel::Off, ReasoningOffBehavior::EffortNone) => Some("none"),
            _ => reasoning.effort(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelCost {
    pub input_micros_per_m: Option<u64>,
    pub output_micros_per_m: Option<u64>,
    pub cache_read_micros_per_m: Option<u64>,
    pub cache_write_micros_per_m: Option<u64>,
}

pub fn current_model_metadata(provider: &str, model: &str) -> Option<ModelMetadata> {
    load_model_metadata(provider, model, CacheFreshness::CurrentOnly)
        .or_else(|| override_metadata(provider, model))
}

pub fn current_reasoning_capabilities(provider: &str, model: &str) -> ReasoningCapabilities {
    if let Some(capabilities) = provider_fixed_reasoning_capabilities(provider) {
        return capabilities;
    }
    current_model_metadata(provider, model)
        .map(|metadata| metadata.reasoning_capabilities())
        .unwrap_or_default()
}

pub fn cached_reasoning_capabilities(provider: &str, model: &str) -> ReasoningCapabilities {
    if let Some(capabilities) = provider_fixed_reasoning_capabilities(provider) {
        return capabilities;
    }
    cached_model_metadata(provider, model)
        .map(|metadata| metadata.reasoning_capabilities())
        .unwrap_or_default()
}

/// Prefer a current row with known reasoning; fall back to a stale-but-known cache row.
///
/// Wire encoding and UI pickers use this so a previously fetched models.dev
/// entry still constrains levels when the current row is missing or incomplete.
/// Preference is reasoning-known-ness, not freshness of other metadata fields.
pub fn known_reasoning_metadata(provider: &str, model: &str) -> Option<ModelMetadata> {
    let current = current_model_metadata(provider, model);
    if current
        .as_ref()
        .is_some_and(|metadata| metadata.reasoning_capabilities().is_known())
    {
        return current;
    }
    let cached = cached_model_metadata(provider, model);
    if cached
        .as_ref()
        .is_some_and(|metadata| metadata.reasoning_capabilities().is_known())
    {
        return cached;
    }
    current.or(cached)
}

/// Prefer current-known capabilities; fall back to a stale-but-known cache row.
///
/// UI surfaces use this so a previously fetched catalog entry still constrains
/// pickers when the current row is missing or incomplete.
pub fn known_reasoning_capabilities(provider: &str, model: &str) -> ReasoningCapabilities {
    if let Some(capabilities) = provider_fixed_reasoning_capabilities(provider) {
        return capabilities;
    }
    known_reasoning_metadata(provider, model)
        .map(|metadata| metadata.reasoning_capabilities())
        .unwrap_or_default()
}

fn provider_fixed_reasoning_capabilities(provider: &str) -> Option<ReasoningCapabilities> {
    let policy = crate::provider::provider_descriptor(provider)?.catalog_reasoning;
    match policy {
        CatalogReasoningPolicy::NotConfigurable => Some(ReasoningCapabilities::NotConfigurable),
        CatalogReasoningPolicy::Levels(levels) => Some(ReasoningCapabilities::Levels(
            crate::model::ReasoningLevelSet::new(levels.keys().copied().collect()),
        )),
        CatalogReasoningPolicy::Unknown
        | CatalogReasoningPolicy::ExactAdvertised
        | CatalogReasoningPolicy::OffByAdvertisedToggle
        | CatalogReasoningPolicy::OffAsNone => None,
    }
}

fn provider_reasoning_is_not_configurable(provider: &str) -> bool {
    crate::provider::provider_descriptor(provider).is_some_and(|descriptor| {
        descriptor.catalog_reasoning == CatalogReasoningPolicy::NotConfigurable
    })
}

pub fn model_metadata_needs_refresh(provider: &str, model: &str) -> bool {
    if provider_reasoning_is_not_configurable(provider) {
        return false;
    }
    load_model_metadata(provider, model, CacheFreshness::CurrentOnly)
        .or_else(|| override_metadata(provider, model))
        .is_none_or(|metadata| !metadata.reasoning_metadata_complete)
}

pub fn cached_model_metadata(provider: &str, model: &str) -> Option<ModelMetadata> {
    load_model_metadata(provider, model, CacheFreshness::AllowStale)
        .or_else(|| override_metadata(provider, model))
}

pub async fn fetch_model_metadata(provider: &str, model: &str) -> Option<ModelMetadata> {
    if let Some(metadata) = load_model_metadata(provider, model, CacheFreshness::CurrentOnly) {
        return Some(metadata);
    }

    // One full catalog hydrate fills every provider-facing row. After that, the
    // requested model is either current in sqlite or genuinely absent.
    ensure_models_dev_catalog().await;
    if let Some(metadata) = load_model_metadata(provider, model, CacheFreshness::CurrentOnly) {
        return Some(metadata);
    }

    override_metadata(provider, model)
}

/// Cache provider for the shared `slug/model` tree.
///
/// The slash keeps this out of custom host names and `catalog` slugs, so
/// model-id lookup never aliases into built-in extract (Anthropic stores
/// Unknown; `api.json` tree rows are ExactAdvertised). Canonical
/// `models.json` rows fill ids no serving provider publishes; their reasoning
/// stays unknown unless the row says the model does not reason.
pub(super) const MODEL_ID_CATALOG_CACHE_PROVIDER: &str = "models.dev/tree";

/// Why a custom host with `catalog_mode = "model-id"` has no models.dev row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogLookupMiss {
    /// The selected model id has no `provider/model` slash.
    BareModelId,
    /// The id split, but that models.dev pair is absent.
    MissingRow {
        source_provider: String,
        source_model: String,
    },
}

/// Some when this model-id host has no catalog row for the selected model.
///
/// The id is split here only to name the models.dev pair in the diagnostic;
/// lookup itself reads the shared tree with the unsplit id.
pub fn custom_model_id_catalog_miss(provider: &str, model: &str) -> Option<CatalogLookupMiss> {
    let descriptor = crate::provider::provider_descriptor(provider)?;
    if !descriptor.is_custom_openai_compatible() {
        return None;
    }
    if descriptor.catalog_lookup() != CatalogLookupMode::ModelId {
        return None;
    }
    if cached_model_metadata(provider, model).is_some() {
        return None;
    }
    Some(match overrides::split_provider_model(model) {
        None => CatalogLookupMiss::BareModelId,
        Some((source_provider, source_model)) => {
            if !hydrate::catalog_snapshot_is_ready() {
                return None;
            }
            CatalogLookupMiss::MissingRow {
                source_provider,
                source_model,
            }
        }
    })
}

/// Cache provider and model id used for the sqlite catalog row.
///
/// Custom hosts can borrow another slug (`catalog = "llmgateway"`) or read the
/// shared model-id tree with unsplit `slug/model` ids
/// (`catalog_mode = "model-id"`). A models.toml
/// `catalog` value or a bound endpoint is handled before this default lookup.
///
/// Built-in providers are deliberately left on their provider-facing name:
/// hydrate writes their rows under that name, not under `metadata_upstream`
/// (`openai-codex` rows, not `openai`), so borrowing the upstream slug here
/// would miss the cache. Only config-defined hosts redirect, and only when
/// that slug is not itself a built-in cache key. `catalog = "openrouter"`
/// rows live under the custom host so they cannot replace Rho OpenRouter.
fn catalog_source_for(
    provider: &str,
    model: &str,
    descriptor: Option<&crate::provider::ProviderDescriptor>,
) -> (String, String) {
    let Some(descriptor) = descriptor.filter(|descriptor| descriptor.is_custom_openai_compatible())
    else {
        return (provider.to_string(), model.to_string());
    };
    match descriptor.catalog_lookup() {
        CatalogLookupMode::ModelId => (
            MODEL_ID_CATALOG_CACHE_PROVIDER.to_string(),
            model.to_string(),
        ),
        CatalogLookupMode::Slug => {
            // The catalog string is the models.dev provider key. Do not run built-in
            // remappers (OpenRouter's owner/model split) on a borrowed slug. A slug
            // that is also a built-in cache key *and* that provider's document
            // (`openrouter`) is keyed by the host so extract is untouched.
            // `openai-codex` is a built-in name whose document is `openai`, so those
            // hosts still rematch the Codex extract rows.
            let upstream = descriptor.metadata_upstream;
            if upstream != provider && !borrowed_slug_collides_with_builtin_extract(upstream) {
                (upstream.to_string(), model.to_string())
            } else {
                (provider.to_string(), model.to_string())
            }
        }
    }
}

/// True when writing borrowed rows under `slug` would collide with a built-in
/// provider's extract keys (`openrouter`). Those rows go under the host name.
/// `openai-codex` is a built-in name whose document is `openai`, so it still
/// rematches extract rows and is not a collision.
fn borrowed_slug_collides_with_builtin_extract(slug: &str) -> bool {
    crate::provider::builtin_providers()
        .iter()
        .any(|descriptor| descriptor.name == slug && descriptor.metadata_upstream == slug)
}

/// Built-in override identity for a cached catalog row.
///
/// Model-id rows live under [`MODEL_ID_CATALOG_CACHE_PROVIDER`] with unsplit
/// `slug/model` ids. Override lookup still uses the real models.dev pair
/// (`openai-codex` + `gpt-5.5`), not the cache namespace.
fn builtin_override_identity(cache_provider: &str, cache_model: &str) -> (String, String) {
    if cache_provider == MODEL_ID_CATALOG_CACHE_PROVIDER {
        if let Some(pair) = overrides::split_provider_model(cache_model) {
            return pair;
        }
    }
    (cache_provider.to_string(), cache_model.to_string())
}

/// These ids are not published in models.dev. Always borrow `source` and scale
/// its token prices. A cached row for the alias id is ignored on purpose.
fn priced_catalog_alias(provider: &str, model: &str) -> Option<(&'static str, u64)> {
    use crate::providers::fast_mode::{GROK_4_7, GROK_4_7_BUILD_FAST, GROK_4_7_FAST_PRICE_SCALE};
    match (provider, model) {
        // `/fast` sends this id for OAuth grok-4.7. It is not a catalog row.
        // Public /v1/models omits it.
        ("xai", GROK_4_7_BUILD_FAST) => Some((GROK_4_7, GROK_4_7_FAST_PRICE_SCALE)),
        _ => None,
    }
}

fn scale_model_cost(mut metadata: ModelMetadata, scale: u64) -> ModelMetadata {
    metadata.cost_default = metadata.cost_default.map(|cost| scale_cost(cost, scale));
    metadata.cost_long_context = metadata
        .cost_long_context
        .map(|cost| scale_cost(cost, scale));
    metadata
}

fn scale_cost(cost: ModelCost, scale: u64) -> ModelCost {
    ModelCost {
        input_micros_per_m: cost
            .input_micros_per_m
            .map(|value| value.saturating_mul(scale)),
        output_micros_per_m: cost
            .output_micros_per_m
            .map(|value| value.saturating_mul(scale)),
        cache_read_micros_per_m: cost
            .cache_read_micros_per_m
            .map(|value| value.saturating_mul(scale)),
        cache_write_micros_per_m: cost
            .cache_write_micros_per_m
            .map(|value| value.saturating_mul(scale)),
    }
}

/// Resolved cache row for the selected model, with overrides applied.
fn load_model_metadata(
    provider: &str,
    model: &str,
    freshness: CacheFreshness,
) -> Option<ModelMetadata> {
    let local = overrides::local_override_table(provider, model);
    if let Some((source_model, scale)) = priced_catalog_alias(provider, model) {
        let mut metadata = scale_model_cost(
            row_from_catalog_source(provider, source_model, None, freshness)?,
            scale,
        );
        // The source name belongs to grok-4.7. Keep the fast id unlabeled
        // until this id's own local table sets one.
        metadata.display_name = None;
        return Some(overrides::merge_optional_toml_override(
            metadata,
            local.as_ref(),
        ));
    }
    row_from_catalog_source(provider, model, local.as_ref(), freshness).or_else(|| {
        // Discovery aliases can't disambiguate a proxy's models.dev identity.
        if crate::provider::provider_descriptor(provider)
            .is_some_and(|d| d.bound_endpoint.is_some())
        {
            return None;
        }
        // Other providers' aliases borrow the listed row with their own overrides.
        let listed = super::provider_models::canonical_model_for_alias(provider, model)?;
        Some(overrides::merge_optional_toml_override(
            row_from_catalog_source(provider, &listed, None, freshness)?,
            local.as_ref(),
        ))
    })
}

/// Whether models.dev has a row for exactly this id, without alias fallback.
/// Discovery uses it to choose which of a model's ids to list.
pub(super) fn has_catalog_row(provider: &str, model: &str) -> bool {
    if crate::provider::provider_descriptor(provider).is_some_and(|d| d.bound_endpoint.is_some()) {
        // Inferring a route's metadata must not change which alias discovery keeps.
        return cliproxyapi::has_exact_row(model);
    }
    row_from_catalog_source(provider, model, None, CacheFreshness::AllowStale).is_some()
}

/// Cache row for `model`, including builtin overrides, provider capabilities,
/// and `local` when this id has its own table. `local` is `None` when borrowing
/// another id so that id's user overrides are not inherited.
fn row_from_catalog_source(
    provider: &str,
    model: &str,
    local: Option<&toml::map::Map<String, toml::Value>>,
    freshness: CacheFreshness,
) -> Option<ModelMetadata> {
    let descriptor = crate::provider::provider_descriptor(provider);
    let explicit = local.and_then(|table| overrides::local_catalog_source(table, model));
    let metadata = if descriptor.is_some_and(|d| d.bound_endpoint.is_some()) {
        cliproxyapi::resolve(model, explicit, freshness)?
    } else {
        let (source, id) =
            explicit.unwrap_or_else(|| catalog_source_for(provider, model, descriptor));
        let metadata = cached_upstream_row(&source, &id, freshness)?;
        let (source, id) = builtin_override_identity(&source, &id);
        overrides::apply_builtin_overrides(&source, &id, metadata)
    };
    let metadata = apply_provider_capabilities(provider, model, metadata);
    Some(overrides::merge_optional_toml_override(metadata, local))
}

fn upstream_row_from_api(
    api: &document::ModelsDevCatalog,
    provider: &str,
    model: &str,
) -> Option<ModelMetadata> {
    let descriptor = crate::provider::provider_descriptor(provider)?;
    let mut row = document::cached_row_from_catalog(
        api,
        descriptor.metadata_upstream_for_model(model),
        descriptor.metadata_model(model),
        descriptor.catalog_reasoning,
    )?;
    if let Some(crate::provider::PriceSource { catalog, prefix }) = descriptor.prices {
        let priced = document::cached_row_from_catalog(
            api,
            catalog,
            &format!("{prefix}{model}"),
            descriptor.catalog_reasoning,
        )
        .unwrap_or_default();
        row.cost_default = priced.cost_default;
        row.cost_long_context = priced.cost_long_context;
        row.long_context_threshold = priced.long_context_threshold;
    }
    Some(row)
}

fn apply_overrides(provider: &str, model: &str, metadata: ModelMetadata) -> ModelMetadata {
    let metadata = overrides::apply_builtin_overrides(provider, model, metadata);
    let metadata = apply_provider_capabilities(provider, model, metadata);
    overrides::apply_local_overrides(provider, model, metadata)
}

/// The most context a model gets while the list that says what the person's
/// plan allows hasn't been read: 256K, the smallest window any plan gives.
const UNREAD_PLAN_CONTEXT_WINDOW: u64 = 262_144;

/// Provider-advertised context and reasoning levels take precedence over the
/// catalog, including its toggle semantics.
fn apply_provider_capabilities(
    provider: &str,
    model: &str,
    mut metadata: ModelMetadata,
) -> ModelMetadata {
    let provider_model = provider_models::cached_provider_model(provider, model);
    if let Some(listed) = provider_model
        .as_ref()
        .and_then(|model| model.context_window)
    {
        metadata.effective_context_window = Some(listed);
    } else if crate::provider::provider_descriptor(provider)
        .is_some_and(|descriptor| descriptor.list_depends_on_plan())
    {
        let known = metadata.effective_context_window;
        metadata.effective_context_window =
            Some(known.map_or(UNREAD_PLAN_CONTEXT_WINDOW, |window| {
                window.min(UNREAD_PLAN_CONTEXT_WINDOW)
            }));
    }
    if let Some(provider_model) = provider_model
        .filter(|_| !provider_models::provider_model_capabilities_need_refresh(provider, model))
    {
        match provider_model.reasoning_capabilities {
            ReasoningCapabilities::Unknown => {}
            ReasoningCapabilities::NotConfigurable => {
                metadata.supported_reasoning_levels = None;
                metadata.reasoning_capabilities_known = true;
                metadata.reasoning_metadata_complete = true;
                metadata.reasoning_control = ReasoningControl::Effort;
            }
            ReasoningCapabilities::Levels(levels) => {
                metadata.supported_reasoning_levels = Some(levels.into_levels());
                metadata.reasoning_capabilities_known = true;
                metadata.reasoning_metadata_complete = true;
                metadata.reasoning_control = ReasoningControl::Effort;
            }
        }
    }
    metadata
}

fn override_metadata(provider: &str, model: &str) -> Option<ModelMetadata> {
    let metadata = apply_overrides(provider, model, ModelMetadata::default());
    metadata_has_values(&metadata).then_some(metadata)
}

fn metadata_has_values(metadata: &ModelMetadata) -> bool {
    metadata.display_name.is_some()
        || metadata.advertised_context_window.is_some()
        || metadata.effective_context_window.is_some()
        || metadata.usable_context_window.is_some()
        || metadata.long_context_threshold.is_some()
        || metadata.max_output_tokens.is_some()
        || metadata.cost_default.is_some()
        || metadata.cost_long_context.is_some()
        || metadata.supported_reasoning_levels.is_some()
        || metadata.reasoning_capabilities_known
        || metadata.reasoning_metadata_complete
        || metadata.reasoning_off_behavior != ReasoningOffBehavior::Omit
        || metadata.image_input != ImageInput::Unknown
        || metadata.reasoning_control != ReasoningControl::Effort
}

pub(crate) async fn fetch_deprecated_provider_models(provider: &str) -> Option<HashSet<String>> {
    let response = fetch_models_dev_api().await?;
    // Reuse the document for a full hydrate when this process has not already
    // marked the snapshot current, so a deprecation check also warms names.
    hydrate::hydrate_from_fetched_api(&response).await;
    Some(document::deprecated_provider_models(&response, provider))
}

async fn fetch_models_dev_api() -> Option<document::ModelsDevCatalog> {
    fetch_models_dev_document("https://models.dev/api.json").await
}

/// Canonical `lab/model` rows; see [`document::ModelsDevCanonicalCatalog`].
async fn fetch_models_dev_canonical() -> Option<document::ModelsDevCanonicalCatalog> {
    fetch_models_dev_document("https://models.dev/models.json").await
}

async fn fetch_models_dev_document<T: serde::de::DeserializeOwned>(url: &str) -> Option<T> {
    crate::reqwest_client_builder()
        .timeout(Duration::from_secs(5))
        .build()
        .ok()?
        .get(url)
        .header("User-Agent", crate::rho_user_agent())
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json::<T>()
        .await
        .ok()
}

/// Bump when the models.dev parser gains fields that older cache rows omit.
/// Older or incomplete rows remain available as stale offline fallback, while
/// explicit fetch paths rehydrate and write them from a catalog snapshot.
///
/// v7: Qwen Token Plan switched from Unknown to ExactAdvertised. Rows written
/// under Unknown stored `reasoning_metadata_complete = true` with no levels, so
/// fetch short-circuited forever. Bump forces rehydrate from models.dev.
///
/// v8: `display_name` added. Older rows are complete without it, so only a bump
/// makes them refetch and pick up the catalog name.
///
/// v9: hydrate also writes non-Rho models.dev slugs so custom hosts can set
/// `catalog = "llmgateway"` and borrow those rows. A version match on an older
/// snapshot would otherwise skip the download forever.
///
/// `sdk_package` was added without a bump: only opencode-go reads it, and that
/// provider registered in the same release, so no older rows can miss it. Bump
/// when an already-registered provider switches to `PreferModelsDevNpm`.
///
/// v10: model-id hosts stopped splitting ids for lookup. They now read the
/// unsplit `slug/model` id from a shared ExactAdvertised tree keyed
/// `models.dev/tree`. Older snapshots hold slug-keyed rows at the wrong keys
/// and parse policy, so they must refetch.
///
/// v11: rows gained an `image_input` key from models.dev `modalities.input`.
/// Older rows would read `Unknown` forever without a refetch.
///
/// v12: the `rho` binary parses numbers with serde_json `arbitrary_precision`,
/// which the price parser rejected, so older rows dropped fractional prices
/// (`glm-5` output `3.2`, every `gpt-5.6-luna` rate). Refetch to restore them.
///
/// v13: rows gained a `reasoning_control` key that retains toggle-only
/// reasoning provenance, so Chat Completions does not serialize the binary
/// UI's Max level as an unadvertised effort value.
///
/// 3.0 moved `image_input` and `reasoning_control` from cache-row sidecars
/// onto [`ModelMetadata`] without a bump: the serialized keys and their
/// defaults are unchanged, so v11+ rows load as before.
///
/// v14: the new `opencode` (Zen) provider reads `sdk_package` and prices from
/// its rows to pick adapters and hide free models. A current older snapshot
/// has no `opencode` rows, so it must refetch.
///
/// v15: the shared model-id tree also holds canonical `models.json` rows for
/// `lab/model` ids no serving provider publishes under that slug. Older
/// snapshots lack them, so those hosts would keep missing for a day.
///
/// v16: the new `mistral` provider reads per-model `reasoning_effort` values
/// from its rows. A current older snapshot has no `mistral` rows, so reasoning
/// would stay unconfigurable until the daily refresh.
///
/// v17: custom hosts parse borrowed `catalog` slugs with `ExactAdvertised`
/// instead of `OffAsNone`. Older rows add Off to models that do not advertise
/// `none`, so Groq's gpt-oss would keep sending an effort it rejects.
///
/// v18: `kimi-code` reads its plan's own rows, with prices from `moonshotai`.
/// Older rows are under the API's ids, so its models would have no levels.
pub(super) const MODEL_METADATA_CACHE_VERSION: i64 = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CacheFreshness {
    CurrentOnly,
    AllowStale,
}

fn cached_upstream_row(
    provider: &str,
    model: &str,
    freshness: CacheFreshness,
) -> Option<ModelMetadata> {
    let (contents, cache_version) =
        with_models_dev_cache(|connection| cached_entry(connection, provider, model))
            .ok()?
            .ok()?;
    decode_cached_row(&contents, cache_version, freshness)
}

fn cached_entry(
    connection: &Connection,
    provider: &str,
    model: &str,
) -> rusqlite::Result<(String, i64)> {
    connection.query_row(
        "select metadata_json, cache_version from model_metadata
         where provider = ?1 and model = ?2",
        params![provider, model],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
}

fn decode_cached_row(
    contents: &str,
    cache_version: i64,
    freshness: CacheFreshness,
) -> Option<ModelMetadata> {
    let cached: ModelMetadata = serde_json::from_str(contents).ok()?;
    if !should_rehydrate_cached_metadata(cache_version, &cached) {
        return Some(cached);
    }

    // Reads are side-effect free. Explicit fetch paths own catalog rehydration
    // and only advance the cache after parsing a complete snapshot.
    (freshness == CacheFreshness::AllowStale).then_some(cached)
}

fn should_rehydrate_cached_metadata(cache_version: i64, cached: &ModelMetadata) -> bool {
    cache_version < MODEL_METADATA_CACHE_VERSION || !cached.reasoning_metadata_complete
}

/// Writes a batch of model metadata rows in a single SQLite transaction with a prepared statement.
fn write_cached_upstream_model_metadata_batch<'a, I>(
    entries: I,
    proxy_index: Option<cliproxyapi::IndexUpdate<'_>>,
) -> usize
where
    I: IntoIterator<Item = (&'a str, &'a str, &'a ModelMetadata)>,
{
    with_models_dev_cache(|connection| {
        let Ok(tx) = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) else {
            return 0;
        };
        let canonical = match proxy_index {
            Some(update) => match update.catalog(&tx) {
                Ok(catalog) => catalog,
                Err(_) => return 0,
            },
            None => None,
        };
        let mut written = 0;
        let mut tree_ids = Vec::new();
        {
            let Ok(mut stmt) = tx.prepare_cached(
                "insert into model_metadata (provider, model, metadata_json, updated_at, cache_version)
                 values (?1, ?2, ?3, strftime('%s', 'now'), ?4)
                 on conflict(provider, model) do update set
                   metadata_json = excluded.metadata_json,
                   updated_at = excluded.updated_at,
                   cache_version = excluded.cache_version",
            ) else {
                return 0;
            };
            for (provider, model, row) in entries {
                if provider == cliproxyapi::PARTIAL_ROWS && canonical.is_none() {
                    continue;
                }
                let Ok(contents) = serde_json::to_string(row) else {
                    continue;
                };
                if stmt
                    .execute(params![
                        provider,
                        model,
                        contents,
                        MODEL_METADATA_CACHE_VERSION
                    ])
                    .is_ok()
                {
                    written += 1;
                    if canonical.is_some() && matches!(provider, MODEL_ID_CATALOG_CACHE_PROVIDER | cliproxyapi::PARTIAL_ROWS) {
                        tree_ids.push((provider, model));
                    }
                } else if canonical.is_some() {
                    return 0;
                }
            }
        }
        if written == 0 {
            return 0;
        }
        if let Some(canonical) = canonical {
            if cliproxyapi::replace_index(&tx, canonical, tree_ids.into_iter()).is_err() {
                return 0;
            }
        }
        if tx.commit().is_err() {
            return 0;
        }
        written
    })
    .unwrap_or_default()
}

pub(super) fn with_models_dev_cache<T>(
    operation: impl FnOnce(&mut Connection) -> T,
) -> rusqlite::Result<T> {
    super::catalog_cache::with_connection(
        models_dev_sqlite_path(),
        super::catalog_cache::Schema::ModelsDev,
        |connection, state| {
            if matches!(state, super::catalog_cache::ConnectionState::Opened) {
                // An externally removed/replaced catalog must not inherit the
                // previous file's process-local hydrate readiness.
                hydrate::set_catalog_ready(false);
            }
            operation(connection)
        },
    )
}

fn models_dev_sqlite_path() -> PathBuf {
    cache_dir().join("models.dev/models-dev-metadata.sqlite3")
}

fn cache_dir() -> PathBuf {
    if let Some(path) = test_cache_dir() {
        return path;
    }
    if let Some(path) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(path).join("rho");
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(path) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(path).join("rho").join("cache");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(path) = crate::paths::home_dir() {
            return path.join("Library").join("Caches").join("rho");
        }
    }
    if let Some(path) = crate::paths::home_dir() {
        return path.join(".cache").join("rho");
    }
    std::env::temp_dir().join("rho-cache")
}

thread_local! {
    static TEST_CACHE_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

pub(super) fn test_cache_dir_override_is_set() -> bool {
    TEST_CACHE_DIR.with(|cache_dir| cache_dir.borrow().is_some())
}

pub(super) fn test_cache_dir() -> Option<PathBuf> {
    TEST_CACHE_DIR.with(|cache_dir| cache_dir.borrow().clone())
}

#[doc(hidden)]
pub fn with_models_dev_cache_dir_for_tests<T>(path: PathBuf, f: impl FnOnce() -> T) -> T {
    let _guard = ModelsDevCacheDirGuard::new(path);
    f()
}

/// Holds the models.dev cache dir for the current thread across awaits.
///
/// Prefer [`with_models_dev_cache_dir_for_tests`] for sync work. Use this when a
/// test must keep the path set while awaiting on a `current_thread` runtime.
#[doc(hidden)]
pub struct ModelsDevCacheDirGuard {
    previous: Option<PathBuf>,
}

impl ModelsDevCacheDirGuard {
    #[doc(hidden)]
    pub fn new(path: PathBuf) -> Self {
        reset_catalog_hydrate_state_for_tests();
        let previous = TEST_CACHE_DIR.with(|cache_dir| cache_dir.replace(Some(path)));
        Self { previous }
    }
}

impl Drop for ModelsDevCacheDirGuard {
    fn drop(&mut self) {
        super::catalog_cache::forget_connection(&models_dev_sqlite_path());
        let previous = self.previous.take();
        TEST_CACHE_DIR.with(|cache_dir| {
            cache_dir.replace(previous);
        });
        reset_catalog_hydrate_state_for_tests();
    }
}

/// Writes a cache row and forgets the provider's cached display names.
#[doc(hidden)]
pub fn write_cached_model_metadata_for_tests(
    provider: &str,
    model: &str,
    metadata: &ModelMetadata,
) {
    write_cached_upstream_model_metadata_batch(
        [(provider, model, metadata)],
        /*proxy_index*/ None,
    );
    super::display_name::forget_provider_display_names(provider);
}

/// Marks the on-disk catalog snapshot current for tests that pre-seed rows.
#[doc(hidden)]
pub fn mark_catalog_snapshot_current_for_tests() {
    hydrate::mark_test_snapshot_current();
}

/// Ages the on-disk catalog snapshot past the freshness window for tests.
///
/// Leaves `cache_version` at the current binary value so only timestamp
/// staleness forces another hydrate.
#[doc(hidden)]
pub fn age_catalog_snapshot_for_tests() {
    hydrate::invalidate_catalog_snapshot();
}

/// Clears process-local hydrate readiness so a test can force another download path.
#[doc(hidden)]
pub fn reset_catalog_hydrate_state_for_tests() {
    hydrate::set_catalog_ready(false);
}

#[cfg(test)]
fn with_models_dev_cache_dir<T>(path: PathBuf, f: impl FnOnce() -> T) -> T {
    with_models_dev_cache_dir_for_tests(path, f)
}

#[cfg(test)]
fn model_metadata_from_api(api: &Value, provider: &str, model: &str) -> Option<ModelMetadata> {
    let policy = crate::provider::provider_descriptor(provider)
        .map(|descriptor| descriptor.catalog_reasoning)
        .unwrap_or(CatalogReasoningPolicy::ExactAdvertised);
    document::cached_row_from_catalog(
        &document::ModelsDevCatalog::from_json_value(api),
        provider,
        model,
        policy,
    )
}

#[cfg(test)]
pub(crate) fn cache_catalog_for_tests(api: &Value) {
    hydrate::hydrate_catalog_from_api(
        &document::ModelsDevCatalog::from_json_value(api),
        &document::ModelsDevCanonicalCatalog::default(),
    );
}

#[cfg(test)]
#[path = "models_dev_tests.rs"]
mod tests;
