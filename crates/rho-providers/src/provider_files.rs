//! Built-in providers, read from `providers/*.star`.
use std::{collections::BTreeMap, sync::LazyLock};

use serde::Deserialize;
use serde_json::{Map, Value};

use super::{
    provider_table::IN_RUST, AuthMode, CatalogConstruction, CatalogLookupMode,
    CatalogReasoningPolicy, ModelIdCodec, OpenAiCompatibleApi, ProviderAuthKind,
    ProviderDescriptor, ProviderModelRefreshKind, ProviderModelSource, ProviderRuntime,
};
use crate::{openai_compatible_dialect::OpenAiCompatibleDialect, reasoning::ReasoningLevel};

const FILES: &[(&str, &str)] = &[
    ("minimax.star", include_str!("../providers/minimax.star")),
    ("poolside.star", include_str!("../providers/poolside.star")),
    (
        "qwen-token-plan.star",
        include_str!("../providers/qwen-token-plan.star"),
    ),
];

static DECLARED: LazyLock<Vec<Declared>> = LazyLock::new(|| {
    let read = |(name, source): &(&str, &str)| {
        read(name, source).unwrap_or_else(|error| panic!("{name}: {error:#}"))
    };
    FILES.iter().flat_map(read).collect()
});

pub(super) static PROVIDERS: LazyLock<Vec<ProviderDescriptor>> = LazyLock::new(|| {
    let declared = DECLARED.iter().map(Declared::descriptor);
    IN_RUST.iter().copied().chain(declared).collect()
});

/// Where a person gets a provider's API key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPage {
    pub url: &'static str,
    /// What a sign-in form says before `url`, if the provider has its own words.
    pub hint: Option<&'static str>,
}

/// The key page that the file of `provider` names, for one declared in a file.
pub fn key_page(provider: &str) -> Option<KeyPage> {
    let declared = DECLARED.iter().find(|declared| declared.id == provider)?;
    declared.logins.iter().find_map(|login| match login {
        Login::ApiKey { page, hint, .. } => Some(KeyPage {
            url: page.as_deref()?,
            hint: hint.as_deref(),
        }),
    })
}

/// The providers a file declares.
fn read(name: &str, source: &str) -> anyhow::Result<Vec<Declared>> {
    let extension = rho_script::declaration::read(name, source.to_owned())?;
    let Extension { name, providers } = serde_json::from_value(extension)?;
    let named = |Entry::Provider(provider)| Declared {
        name: name.clone(),
        ..provider
    };
    Ok(providers.into_iter().map(named).collect())
}

/// The levels a provider offers, and the request fields each one adds.
pub(crate) type ThinkingLevels = BTreeMap<ReasoningLevel, Map<String, Value>>;

/// A file's `extension(...)`.
#[derive(Deserialize)]
struct Extension {
    name: String,
    providers: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Entry {
    Provider(Declared),
}

/// A file's `provider(...)`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declared {
    /// Its extension's name.
    #[serde(skip)]
    name: String,
    id: String,
    format: Format,
    url: String,
    /// Its name on models.dev.
    catalog: String,
    /// Starts every model id in a request, and is left out everywhere else.
    model_prefix: Option<String>,
    default_model: Option<String>,
    logins: Vec<Login>,
    /// Without it, models.dev says which levels each model has.
    thinking: Option<ThinkingLevels>,
    #[serde(default)]
    tool_calls: ToolCalls,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Format {
    ChatCompletions,
    Anthropic,
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum ToolCalls {
    #[default]
    Strict,
    /// Accepts tool calls that leave out an id or an index.
    Lenient,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Login {
    ApiKey {
        env: String,
        /// Where a person gets a key.
        page: Option<String>,
        /// What a sign-in form says before `page`, if not "Get a key at".
        hint: Option<String>,
    },
}

impl Declared {
    /// Runs once per provider, so what it leaks stays small.
    fn descriptor(&'static self) -> ProviderDescriptor {
        let Self { name, id, .. } = self;
        let auth_modes = self.logins.iter().map(|login| match login {
            Login::ApiKey { env, .. } => {
                let label = format!("{name} API key").leak();
                AuthMode {
                    id: format!("{id}-api-key").leak(),
                    login_label: label,
                    auth_kind: ProviderAuthKind::ApiKey {
                        env_var: env,
                        account: format!("provider:{id}:api-key").leak(),
                        entry_label: label,
                        missing_message: format!("missing {label}; run /login {id} in the TUI or set {env} as a CI/dev override").leak(),
                    },
                }
            }
        });
        let (model_refresh, openai_compatible_api) = match self.format {
            Format::ChatCompletions => (
                ProviderModelRefreshKind::OpenAiCompatible,
                OpenAiCompatibleApi::ChatCompletions,
            ),
            Format::Anthropic => (
                ProviderModelRefreshKind::AnthropicCompatible,
                OpenAiCompatibleApi::AnthropicMessages,
            ),
        };
        let thinking = self.thinking.as_ref();
        ProviderDescriptor {
            runtime: ProviderRuntime::OpenAiCompatible {
                dialect: OpenAiCompatibleDialect::Declared {
                    lenient_tool_calls: self.tool_calls == ToolCalls::Lenient,
                    thinking,
                },
                default_api_base: &self.url,
                catalog_construction: CatalogConstruction::Runtime,
            },
            name: id,
            display_name: name,
            auth_modes: auth_modes.collect::<Vec<_>>().leak(),
            model_source: ProviderModelSource::CachedProviderModels,
            model_refresh: Some(model_refresh),
            model_id_codec: self
                .model_prefix
                .as_deref()
                .map_or(ModelIdCodec::Plain, ModelIdCodec::Prefixed),
            metadata_upstream: &self.catalog,
            catalog_lookup: CatalogLookupMode::Slug,
            bound_endpoint: None,
            openai_compatible_api,
            catalog_reasoning: thinking.map_or(
                CatalogReasoningPolicy::ExactAdvertised,
                CatalogReasoningPolicy::Levels,
            ),
            default_model: self.default_model.as_deref(),
        }
    }
}

#[cfg(test)]
#[path = "provider_files_tests.rs"]
mod tests;
