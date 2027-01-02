use std::sync::OnceLock;

use serde::Deserialize;

use crate::{
    credentials::{auth_has_credentials, CredentialStore},
    model::provider_models,
    provider::{
        self, AuthMode, AuthStanding, ProviderAuthKind, ProviderDescriptor, ProviderModelSource,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelCatalogEntry {
    pub provider: String,
    pub model: String,
    pub display_name: String,
    pub auth_modes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginGroup {
    pub id: String,
    pub prompt: String,
    pub methods: Vec<LoginMethod>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginMethod {
    pub prompt: String,
    pub target: LoginTarget,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginTarget {
    pub provider: String,
    pub auth: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSelection {
    pub provider: String,
    pub model: String,
    pub auth: String,
    pub from_catalog: bool,
}

/// Why a `provider/model` reference cannot be the chat model.
///
/// Non-exhaustive: new variants land in minor releases.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ModelSelectionError {
    #[error("unknown provider '{provider}' for model selection")]
    UnknownProvider { provider: String },
    #[error("model '{model}' is available from multiple providers; use /model provider/model")]
    AmbiguousModel { model: String },
    #[error("model selection cannot be empty")]
    Empty,
    #[error("provider '{provider}' serves decision models, not chat models")]
    DecisionOnly { provider: String },
    #[error("model '{model}' is not available for provider '{provider}'. {hint}")]
    UnavailableModel {
        provider: String,
        model: String,
        hint: &'static str,
    },
}

#[derive(Deserialize)]
struct ModelCatalogFile {
    openai_codex_models: Vec<String>,
    xai_models: Vec<String>,
}

const MODEL_CATALOG_TOML: &str = include_str!("models.toml");
static MODEL_CATALOG: OnceLock<Vec<ModelCatalogEntry>> = OnceLock::new();

pub fn implemented_providers() -> Vec<&'static str> {
    provider::providers()
        .iter()
        .map(|provider| provider.name)
        .collect()
}

pub fn model_catalog() -> &'static [ModelCatalogEntry] {
    MODEL_CATALOG.get_or_init(|| parse_model_catalog(MODEL_CATALOG_TOML))
}

pub fn available_models_for_auths(auths: &[String]) -> Vec<ModelCatalogEntry> {
    available_models_for_auths_from(model_catalog(), auths)
}

/// Enumerate registered providers' static and locally cached models without
/// credential filtering or network discovery. Auth modes describe each model's
/// supported modes, not credentials available to the caller.
pub fn locally_known_models() -> Vec<ModelCatalogEntry> {
    enumerate_models(model_catalog(), |_| true)
}

struct CrossProviderLoginGroup {
    id: &'static str,
    prompt: &'static str,
    methods: &'static [CrossProviderLoginMethod],
}

struct CrossProviderLoginMethod {
    auth: &'static str,
    /// Row text when the auth kind's generic prompt ("API Key", "OAuth") would
    /// not tell this group's methods apart. `None` uses the generic prompt.
    prompt: Option<&'static str>,
}

impl CrossProviderLoginMethod {
    const fn generic(auth: &'static str) -> Self {
        Self { auth, prompt: None }
    }

    const fn named(auth: &'static str, prompt: &'static str) -> Self {
        Self {
            auth,
            prompt: Some(prompt),
        }
    }
}

/// Cross-provider login groups that attach foreign auth modes under one picker entry.
///
/// Single-provider groups are derived from [`provider::providers`]; only groupings that
/// span providers (OpenAI+Codex, Moonshot+Kimi, OpenCode Go+Zen) need an explicit spec.
///
/// Auth prompts are derived from registry metadata so `ApiKey`/`OAuth` wording stays
/// consistent with the provider descriptor. Each group lists auth profile ids; the
/// prompt comes from the descriptor at build time unless a method names its own.
const CROSS_PROVIDER_LOGIN_GROUPS: &[CrossProviderLoginGroup] = &[
    CrossProviderLoginGroup {
        id: "openai",
        prompt: "OpenAI",
        methods: &[
            CrossProviderLoginMethod::generic("api-key"),
            CrossProviderLoginMethod::generic("codex"),
        ],
    },
    CrossProviderLoginGroup {
        id: "moonshot",
        prompt: "Moonshot AI",
        methods: &[
            CrossProviderLoginMethod::generic("moonshot-api-key"),
            CrossProviderLoginMethod::generic("kimi-oauth"),
        ],
    },
    CrossProviderLoginGroup {
        id: "opencode",
        prompt: "OpenCode",
        methods: &[
            CrossProviderLoginMethod::named("opencode-api-key", "Zen pay-as-you-go"),
            CrossProviderLoginMethod::named("opencode-go-api-key", "Go subscription"),
        ],
    },
];

pub fn login_groups() -> Vec<LoginGroup> {
    let mut claimed_auths = std::collections::BTreeSet::<&'static str>::new();
    let mut groups = Vec::new();

    for group in CROSS_PROVIDER_LOGIN_GROUPS {
        let methods = group
            .methods
            .iter()
            .map(|method| {
                claimed_auths.insert(method.auth);
                let (descriptor, mode) = provider::resolve_auth_mode(method.auth)
                    .expect("login group targets must reference registered auth profiles");
                LoginMethod {
                    prompt: method
                        .prompt
                        .unwrap_or_else(|| login_method_prompt(mode.auth_kind))
                        .to_string(),
                    target: LoginTarget {
                        provider: descriptor.name.into(),
                        auth: mode.id.into(),
                        label: mode.login_label.into(),
                    },
                }
            })
            .collect::<Vec<_>>();
        groups.push(LoginGroup {
            id: group.id.into(),
            prompt: group.prompt.into(),
            methods,
        });
    }

    for descriptor in provider::providers() {
        let modes = descriptor
            .auth_modes()
            .filter(|mode| mode.auth_kind != ProviderAuthKind::None)
            .filter(|mode| !claimed_auths.contains(mode.id))
            .collect::<Vec<_>>();
        if modes.is_empty() {
            continue;
        }
        for mode in &modes {
            claimed_auths.insert(mode.id);
        }
        groups.push(LoginGroup {
            id: descriptor.name.into(),
            prompt: descriptor.display_name.into(),
            methods: modes
                .into_iter()
                .map(|mode| LoginMethod {
                    prompt: login_method_prompt(mode.auth_kind).into(),
                    target: LoginTarget {
                        provider: descriptor.name.into(),
                        auth: mode.id.into(),
                        label: mode.login_label.into(),
                    },
                })
                .collect(),
        });
    }

    groups.sort_by(|left, right| left.prompt.cmp(&right.prompt));
    groups
}

fn login_method_prompt(auth_kind: ProviderAuthKind) -> &'static str {
    match auth_kind {
        ProviderAuthKind::None => "None",
        ProviderAuthKind::ApiKey { .. } => "API Key",
        ProviderAuthKind::OllamaDeviceKey { .. } => "Device Key",
        ProviderAuthKind::AwsCli { .. } => "AWS login",
        ProviderAuthKind::Command { .. } => "Command",
        ProviderAuthKind::CodexOAuth { .. }
        | ProviderAuthKind::GithubCopilotDevice { .. }
        | ProviderAuthKind::XaiOAuth { .. }
        | ProviderAuthKind::BearerCredential { .. }
        | ProviderAuthKind::KimiOAuth { .. } => "OAuth",
        ProviderAuthKind::MetaOAuth { .. } => "Subscription",
    }
}

/// Generic prompt for an auth profile's kind ("API Key", "OAuth"), even when
/// a login group shows that method under its own name.
///
/// # Next major
///
/// NEXT_MAJOR(rho-providers): remove `generic_login_method_prompt`; nothing in rho calls it.
pub fn generic_login_method_prompt(auth: &str) -> Option<&'static str> {
    provider::resolve_auth_mode(auth).map(|(_, mode)| login_method_prompt(mode.auth_kind))
}

/// The name a cross-provider login group gives the method of `auth` where
/// its kind's generic prompt would not tell the group's methods apart, as
/// OpenCode's "Zen pay-as-you-go"; `None` for a method shown by its kind.
pub fn named_login_method_prompt(auth: &str) -> Option<&'static str> {
    CROSS_PROVIDER_LOGIN_GROUPS
        .iter()
        .flat_map(|group| group.methods)
        .find(|method| method.auth == auth)
        .and_then(|method| method.prompt)
}

pub fn login_group(id: &str) -> Option<LoginGroup> {
    login_groups().into_iter().find(|group| group.id == id)
}

pub fn login_targets() -> Vec<LoginTarget> {
    provider::providers()
        .into_iter()
        .flat_map(|provider| {
            provider
                .auth_modes()
                .filter(|mode| mode.auth_kind != ProviderAuthKind::None)
                .map(|mode| LoginTarget {
                    provider: provider.name.into(),
                    auth: mode.id.into(),
                    label: mode.login_label.into(),
                })
        })
        .collect()
}

pub fn login_target_for_auth(auth: &str) -> Option<LoginTarget> {
    login_targets()
        .into_iter()
        .find(|target| target.auth == auth)
}

pub fn login_target_for_provider(provider: &str) -> Option<LoginTarget> {
    // Prefer an exact auth profile id, then a unique provider with one login mode.
    if let Some(target) = login_target_for_auth(provider) {
        return Some(target);
    }
    let matches = login_targets()
        .into_iter()
        .filter(|target| target.provider == provider)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    }
}

pub fn default_model_for_provider(provider: &str) -> Option<String> {
    let descriptor = provider::provider_descriptor(provider)?;
    match descriptor.model_source {
        ProviderModelSource::CachedProviderModels => {
            let cached = provider_models::cached_provider_models(provider);
            preferred_cached_default(provider, descriptor.default_model, &cached)
        }
        ProviderModelSource::StaticCatalog => static_catalog_default_model(provider),
    }
}

/// Prefer the descriptor default when present in cache; otherwise use the first listed model.
///
/// Cache order is lexicographic by model id, so "first cached" is not a product preference.
///
/// A default that is an alias of a listed row (`mistral-medium-latest`) counts
/// as present and is returned as written, so a floating alias is not pinned to
/// the dated id the picker lists.
fn preferred_cached_default(
    provider: &str,
    default_model: Option<&str>,
    cached: &[provider_models::ProviderModel],
) -> Option<String> {
    if let Some(preferred) = default_model {
        let listed = provider_models::listed_model_id(provider, preferred);
        if cached.iter().any(|entry| entry.model == listed) {
            return Some(preferred.to_string());
        }
    }
    cached.first().map(|first| first.model.clone())
}

fn static_catalog_default_model(provider: &str) -> Option<String> {
    model_catalog()
        .iter()
        .find(|entry| entry.provider == provider)
        .map(|entry| entry.model.clone())
}

fn descriptor_default_model(provider: &str) -> Option<&'static str> {
    provider::provider_descriptor(provider).and_then(|descriptor| descriptor.default_model)
}

/// Auth context a caller resolves model selections against.
///
/// Selection keeps `current` when the target provider offers it and it is in
/// `available`, unless it is keyless. Else nobody chose an auth, and it takes
/// from `available`, in this order: an account someone signed in to, an API
/// key, then access rho has no proof anyone set up (keyless, an AWS login). A
/// model the provider's list leaves out takes a key before an account, which
/// may not serve it. With nothing available it is the provider default.
#[derive(Clone, Copy)]
pub struct SelectionAuthContext<'a> {
    /// The auth mode active before the selection, if any.
    pub current: Option<&'a str>,
    /// Auth modes with stored credentials.
    pub available: &'a [String],
}

impl SelectionAuthContext<'_> {
    /// No credential store in scope; selection keeps the provider default auth.
    pub fn none() -> SelectionAuthContext<'static> {
        SelectionAuthContext {
            current: None,
            available: &[],
        }
    }

    /// Selects one of the candidate modes, for a model the provider lists.
    /// Without credential context that is the first, the provider default.
    pub fn select(&self, auth_modes: &[String]) -> String {
        self.select_unless(auth_modes, || false)
    }

    /// Selects one of `provider`'s modes for `model`, which its list may
    /// leave out: config can name a model that is on no list.
    pub fn select_for_model(&self, provider: &str, model: &str) -> String {
        self.select_unless(&provider_auth_mode_ids(provider), || {
            is_unlisted(provider, model)
        })
    }

    /// The one place that ranks auths nobody chose. `unlisted` reads the
    /// provider's list, so it is only asked when the answer decides.
    fn select_unless(&self, auth_modes: &[String], unlisted: impl FnOnce() -> bool) -> String {
        let mut available: Vec<(AuthStanding, &String)> = auth_modes
            .iter()
            .filter(|mode| self.available.contains(mode))
            .map(|mode| (standing(mode), mode))
            .collect();
        let current = self
            .current
            .filter(|auth| *auth != provider::KEYLESS_AUTH)
            .filter(|auth| available.iter().any(|(_, mode)| mode == auth));
        if let Some(current) = current {
            return current.to_owned();
        }
        available.sort_by_key(|(standing, _)| *standing);
        let key = available
            .iter()
            .find(|(standing, _)| *standing == AuthStanding::ApiKey);
        let picked = match (available.first(), key) {
            (Some((AuthStanding::SignedIn, _)), Some(key)) if unlisted() => Some(key),
            (first, _) => first,
        };
        picked
            .map(|(_, mode)| (*mode).clone())
            .or_else(|| auth_modes.first().cloned())
            .unwrap_or_else(|| "api-key".into())
    }
}

/// [`ProviderDescriptor::discovery_auth`]: a list is for no one model, so its
/// account is the one listed models run on.
pub(crate) fn list_auth(descriptor: ProviderDescriptor, store: &dyn CredentialStore) -> AuthMode {
    let ids = |modes: Vec<AuthMode>| -> Vec<String> {
        modes.iter().map(|mode| mode.id.to_owned()).collect()
    };
    let available = descriptor
        .auth_modes()
        .filter(|mode| auth_has_credentials(store, mode.id).unwrap_or(false))
        .collect();
    let selected = SelectionAuthContext {
        current: None,
        available: &ids(available),
    }
    .select(&ids(descriptor.auth_modes().collect()));
    descriptor
        .auth_mode(&selected)
        .unwrap_or_else(|| descriptor.default_auth())
}

/// An auth no provider registers counts as a key: someone named it.
fn standing(auth: &str) -> AuthStanding {
    provider::resolve_auth_mode(auth)
        .map_or(AuthStanding::ApiKey, |(_, mode)| mode.auth_kind.standing())
}

/// Whether rho has a list of `provider`'s models and `model` is not on it.
fn is_unlisted(provider: &str, model: &str) -> bool {
    if !provider_uses_cached_models(provider) {
        return !model_catalog()
            .iter()
            .any(|entry| entry.provider == provider && entry.model == model);
    }
    let cached = provider_models::cached_provider_models(provider);
    let listed = provider_models::listed_model_id(provider, model);
    !cached.is_empty() && cached.iter().all(|entry| entry.model != listed)
}

pub fn resolve_model_selection_for_provider(
    provider: &str,
    model: &str,
    auth_context: SelectionAuthContext<'_>,
) -> Result<ModelSelection, ModelSelectionError> {
    resolve_model_selection_for_provider_from(
        model_catalog(),
        provider.trim(),
        model.trim(),
        auth_context,
    )
}

pub fn resolve_model_selection_for_auths(
    input: &str,
    current_provider: &str,
    auth: &str,
    available_auths: &[String],
) -> Result<ModelSelection, ModelSelectionError> {
    resolve_model_selection_from(
        model_catalog(),
        input,
        current_provider,
        auth,
        available_auths,
    )
}

fn parse_model_catalog(text: &str) -> Vec<ModelCatalogEntry> {
    let file: ModelCatalogFile =
        toml::from_str(text).expect("embedded model catalog must be valid");
    let mut entries = model_entries("openai-codex", "codex", file.openai_codex_models);
    let mut xai_models = model_entries("xai", "xai-api-key", file.xai_models);
    for entry in &mut xai_models {
        entry.auth_modes.push("xai-oauth".into());
    }
    entries.extend(xai_models);
    entries
}

fn model_entries(provider: &str, auth: &str, models: Vec<String>) -> Vec<ModelCatalogEntry> {
    models
        .into_iter()
        .map(|model| ModelCatalogEntry {
            provider: provider.to_string(),
            display_name: model.clone(),
            model,
            auth_modes: vec![auth.to_string()],
        })
        .collect()
}

fn available_models_for_auths_from(
    catalog: &[ModelCatalogEntry],
    auths: &[String],
) -> Vec<ModelCatalogEntry> {
    enumerate_models(catalog, |mode| auths.iter().any(|auth| auth == mode))
}

fn enumerate_models(
    catalog: &[ModelCatalogEntry],
    include_auth: impl Fn(&str) -> bool,
) -> Vec<ModelCatalogEntry> {
    let mut models = catalog
        .iter()
        .filter(|entry| implemented_providers().contains(&entry.provider.as_str()))
        .filter(|entry| provider_uses_static_catalog(&entry.provider))
        .filter(|entry| entry.auth_modes.iter().any(|mode| include_auth(mode)))
        .cloned()
        .collect::<Vec<_>>();
    // Each listed provider's default model, as `default_model_for_provider`
    // picks it, under the id its row is listed with: a static provider's
    // first catalog entry, a cached provider's preferred cached model.
    let mut defaults = std::collections::HashMap::<String, String>::new();
    for entry in &models {
        defaults
            .entry(entry.provider.clone())
            .or_insert_with(|| entry.model.clone());
    }
    for provider in provider::providers()
        .iter()
        .filter(|provider| provider_uses_cached_models(provider.name))
    {
        let available_modes = provider
            .auth_modes()
            .filter(|mode| include_auth(mode.id))
            .map(|mode| mode.id.to_string())
            .collect::<Vec<_>>();
        if available_modes.is_empty() {
            continue;
        }
        let cached = provider_models::cached_provider_models(provider.name);
        if let Some(model) =
            preferred_cached_default(provider.name, provider.default_model, &cached)
        {
            let listed = provider_models::listed_model_id(provider.name, &model);
            defaults.insert(provider.name.to_owned(), listed);
        }
        models.extend(cached_provider_entries(cached, &available_modes));
    }
    // `rho/model/list` documents this order: by provider, its default model
    // first, so a setup screen can preselect a provider's first row.
    let is_default = |entry: &ModelCatalogEntry| {
        defaults
            .get(&entry.provider)
            .is_some_and(|model| *model == entry.model)
    };
    models.sort_by(|left, right| {
        left.provider
            .cmp(&right.provider)
            .then_with(|| is_default(right).cmp(&is_default(left)))
            .then_with(|| left.model.cmp(&right.model))
    });
    models
}

fn cached_provider_entries(
    cached: Vec<provider_models::ProviderModel>,
    auth_modes: &[String],
) -> Vec<ModelCatalogEntry> {
    cached
        .into_iter()
        .map(|model| ModelCatalogEntry {
            provider: model.provider,
            display_name: model.display_name,
            model: model.model,
            auth_modes: auth_modes.to_vec(),
        })
        .collect()
}

fn provider_uses_cached_models(provider: &str) -> bool {
    provider::provider_descriptor(provider)
        .map(|descriptor| descriptor.model_source == ProviderModelSource::CachedProviderModels)
        .unwrap_or(false)
}

fn provider_uses_static_catalog(provider: &str) -> bool {
    provider::provider_descriptor(provider)
        .map(|descriptor| descriptor.model_source == ProviderModelSource::StaticCatalog)
        .unwrap_or(false)
}

fn unavailable_model_error(provider: &str, model: &str) -> ModelSelectionError {
    let collects_login_endpoint = provider::provider_descriptor(provider)
        .is_some_and(|descriptor| descriptor.records_login_in_config());
    let hint = if collects_login_endpoint {
        // Rho refreshes such a host only after its /login, which also refreshes.
        "Run /login for this provider to set it up and refresh its models."
    } else if provider_uses_cached_models(provider) {
        "Run /refresh-models to update available models."
    } else {
        "Choose a model from the provider allowlist."
    };
    ModelSelectionError::UnavailableModel {
        provider: provider.to_string(),
        model: model.to_string(),
        hint,
    }
}

fn selection_from_entry(
    entry: &ModelCatalogEntry,
    auth_context: SelectionAuthContext<'_>,
) -> ModelSelection {
    ModelSelection {
        provider: entry.provider.clone(),
        model: entry.model.clone(),
        auth: auth_context.select(&entry.auth_modes),
        from_catalog: true,
    }
}

fn provider_auth_mode_ids(provider: &str) -> Vec<String> {
    provider::provider_descriptor(provider)
        .map(|descriptor| {
            descriptor
                .auth_modes()
                .map(|mode| mode.id.to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn resolve_model_selection_from(
    catalog: &[ModelCatalogEntry],
    input: &str,
    current_provider: &str,
    auth: &str,
    available_auths: &[String],
) -> Result<ModelSelection, ModelSelectionError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(ModelSelectionError::Empty);
    }

    let auth_context = SelectionAuthContext {
        current: Some(auth),
        available: available_auths,
    };
    if let Some((provider, model)) = input.split_once('/') {
        return resolve_model_selection_for_provider_from(
            catalog,
            provider.trim(),
            model.trim(),
            auth_context,
        );
    }

    let auths = if available_auths.is_empty() {
        vec![auth.to_string()]
    } else {
        available_auths.to_vec()
    };
    let matches = available_models_for_auths_from(catalog, &auths)
        .into_iter()
        .filter(|entry| entry.model == input)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [entry] => Ok(selection_from_entry(entry, auth_context)),
        [] => Err(unavailable_model_error(current_provider, input)),
        _ => Err(ModelSelectionError::AmbiguousModel {
            model: input.to_string(),
        }),
    }
}

fn resolve_model_selection_for_provider_from(
    catalog: &[ModelCatalogEntry],
    provider: &str,
    model: &str,
    auth_context: SelectionAuthContext<'_>,
) -> Result<ModelSelection, ModelSelectionError> {
    if provider.is_empty() || model.is_empty() {
        return Err(ModelSelectionError::Empty);
    }
    let (provider, alias_auth) = provider::legacy_provider_alias(provider)
        .map(|(provider, auth)| (provider, Some(auth)))
        .unwrap_or((provider, None));
    // A legacy provider alias names its auth mode explicitly, so it overrides
    // the caller's current auth.
    let auth_context = SelectionAuthContext {
        current: alias_auth.or(auth_context.current),
        ..auth_context
    };
    if !implemented_providers().contains(&provider) {
        return Err(ModelSelectionError::UnknownProvider {
            provider: provider.to_string(),
        });
    }
    if provider::provider_descriptor(provider).is_some_and(|descriptor| !descriptor.serves_chat()) {
        return Err(ModelSelectionError::DecisionOnly {
            provider: provider.to_string(),
        });
    }
    if provider_uses_cached_models(provider) {
        let model_id = provider::provider_descriptor(provider).map_or_else(
            || model.to_string(),
            |descriptor| descriptor.canonicalize_model_id(model),
        );
        let selected_model = provider_models::cached_provider_model(provider, &model_id)
            .map(|entry| entry.model)
            .or_else(|| {
                (descriptor_default_model(provider) == Some(model_id.as_str())
                    && !(provider_models::provider_models_are_fresh(provider)
                        && is_unlisted(provider, &model_id)))
                .then_some(model_id)
            });
        let Some(selected_model) = selected_model else {
            return Err(unavailable_model_error(provider, model));
        };
        return Ok(ModelSelection {
            provider: provider.to_string(),
            auth: auth_context.select_for_model(provider, &selected_model),
            model: selected_model,
            from_catalog: true,
        });
    }
    catalog
        .iter()
        .find(|entry| entry.provider == provider && entry.model == model)
        .map(|entry| selection_from_entry(entry, auth_context))
        .ok_or_else(|| unavailable_model_error(provider, model))
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
