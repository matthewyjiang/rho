//! Built-in providers, read from `providers/*.star`.
use std::{collections::BTreeMap, sync::LazyLock};

use rho_script::{
    language::{
        Account, ApiKey, BrowserKey, Effort, Format, Level, Limits, Login, Provider, ToolCalls,
    },
    Call,
};
use serde_json::{Map, Value};

use super::{
    provider_table::IN_RUST, AuthMode, BrowserKeyLogin, CatalogConstruction, CatalogLookupMode,
    CatalogReasoningPolicy, ModelIdCodec, OpenAiCompatibleApi, PriceSource, ProviderAuthKind,
    ProviderDescriptor, ProviderModelRefreshKind, ProviderModelSource, ProviderRuntime,
};
use crate::{
    auth::account_token::AccountSignIn, openai_compatible_dialect::OpenAiCompatibleDialect,
    provider_limits::ProviderLimits, reasoning::ReasoningLevel, system_one::SystemOneLimits,
};

const FILES: &[(&str, &str)] = &[
    (
        "kimi-code.star",
        include_str!("../providers/kimi-code.star"),
    ),
    ("minimax.star", include_str!("../providers/minimax.star")),
    ("moonshot.star", include_str!("../providers/moonshot.star")),
    (
        "openrouter.star",
        include_str!("../providers/openrouter.star"),
    ),
    ("poolside.star", include_str!("../providers/poolside.star")),
    (
        "qwen-token-plan.star",
        include_str!("../providers/qwen-token-plan.star"),
    ),
    ("typesafe.star", include_str!("../providers/typesafe.star")),
];

static DECLARED: LazyLock<Vec<Declared>> = LazyLock::new(|| {
    let read = |(name, source): &(&'static str, &'static str)| {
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
        Login::ApiKey(ApiKey { page, hint, .. }) => Some(KeyPage {
            url: page.as_deref()?,
            hint: hint.as_deref(),
        }),
        Login::BrowserKey(_) | Login::Account(_) => None,
    })
}

pub(crate) static LIMITS: LazyLock<Vec<ProviderLimits>> = LazyLock::new(|| {
    let read = |provider: &'static Declared| {
        let Call(Limits { url, read }) = provider.limits.as_ref()?;
        Some(ProviderLimits {
            provider: PROVIDERS.iter().find(|known| known.name == provider.id)?,
            url,
            read: &read.function,
            file: provider.file,
        })
    };
    DECLARED.iter().filter_map(read).collect()
});

/// The providers a file declares.
fn read(name: &'static str, source: &'static str) -> anyhow::Result<Vec<Declared>> {
    let extension = rho_script::read(name, source.to_owned())?;
    let named = |Call(provider): Call<Provider>| {
        if let Some(Call(Limits { url, .. })) = &provider.limits {
            anyhow::ensure!(url.starts_with("https://"), "limits need an https address");
        }
        Ok(Declared {
            name: extension.name.clone(),
            file: (name, source),
            levels: provider.thinking.as_ref().map(|levels| {
                let level = |Call(level): &Call<Level>| (level.level.into(), level.request.clone());
                levels.iter().map(level).collect()
            }),
            provider,
        })
    };
    extension.providers.into_iter().map(named).collect()
}

/// Whether a provider's file says that this address reads gzip bodies.
pub(crate) fn accepts_gzip(url: &str) -> bool {
    DECLARED.iter().any(|provider| {
        url.strip_prefix(&provider.url)
            .is_some_and(|path| provider.gzip.iter().any(|gzip| gzip == path))
    })
}

/// The levels a provider offers, and the request fields each one adds.
pub(crate) type ThinkingLevels = BTreeMap<ReasoningLevel, Map<String, Value>>;

/// What replaces the catalog's levels and a plain `reasoning_effort`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeclaredThinking {
    Levels(&'static ThinkingLevels),
    Effort(&'static Effort),
}

/// A provider with the names its descriptor needs.
struct Declared {
    /// Its extension's name.
    name: String,
    /// The name and text of its file.
    file: (&'static str, &'static str),
    /// [`Provider::thinking`] by level.
    levels: Option<ThinkingLevels>,
    provider: Provider,
}

impl std::ops::Deref for Declared {
    type Target = Provider;

    fn deref(&self) -> &Provider {
        &self.provider
    }
}

impl Declared {
    /// Runs once per provider, so what it leaks stays small.
    fn descriptor(&'static self) -> ProviderDescriptor {
        let (name, id) = (&self.name, &self.id);
        let auth_modes = self.logins.iter().map(|login| match login {
            Login::ApiKey(ApiKey { env, label, .. }) => {
                let label = label
                    .as_deref()
                    .unwrap_or_else(|| format!("{name} API key").leak());
                AuthMode {
                    id: format!("{id}-api-key").leak(),
                    login_label: label,
                    auth_kind: ProviderAuthKind::ApiKey {
                        env_var: env,
                        account: format!("provider:{id}:api-key").leak(),
                        entry_label: label,
                        missing_message: missing(label, id, env),
                    },
                }
            }
            Login::BrowserKey(BrowserKey {
                env,
                authorize,
                exchange,
            }) => {
                let login_id = format!("{id}-oauth").leak();
                AuthMode {
                    id: login_id,
                    login_label: format!("{name} OAuth").leak(),
                    auth_kind: ProviderAuthKind::BrowserKey {
                        env_var: env,
                        account: format!("provider:{id}:oauth-key").leak(),
                        missing_message: missing(
                            &format!("{name} OAuth credentials"),
                            login_id,
                            env,
                        ),
                        login: Box::leak(Box::new(BrowserKeyLogin {
                            provider_label: name,
                            authorize_url: authorize,
                            exchange_url: exchange,
                        })),
                    },
                }
            }
            Login::Account(Account {
                id: login_id,
                env,
                client_id,
                device,
                token,
            }) => {
                let label = format!("{name} OAuth").leak();
                AuthMode {
                    id: login_id,
                    login_label: label,
                    auth_kind: ProviderAuthKind::Account(Box::leak(Box::new(AccountSignIn {
                        name,
                        id: login_id,
                        env_var: env,
                        account: format!("provider:{id}:tokens").leak(),
                        missing_message: missing(&format!("{label} credentials"), login_id, env),
                        client_id,
                        device_url: device,
                        token_url: token,
                    }))),
                }
            }
        });
        let (model_refresh, openai_compatible_api) = match self.format {
            Format::ChatCompletions => (
                Some(ProviderModelRefreshKind::OpenAiCompatible),
                OpenAiCompatibleApi::ChatCompletions,
            ),
            Format::Anthropic => (
                Some(ProviderModelRefreshKind::AnthropicCompatible),
                OpenAiCompatibleApi::AnthropicMessages,
            ),
            // Its models answer questions and are listed apart from chat.
            Format::SystemOne => (None, OpenAiCompatibleApi::ChatCompletions),
        };
        let levels = self.levels.as_ref().map(DeclaredThinking::Levels);
        let thinking = levels.or(self
            .effort
            .as_ref()
            .map(|it| DeclaredThinking::Effort(&it.0)));
        let runtime = match self.format {
            Format::SystemOne => ProviderRuntime::SystemOne {
                default_api_base: &self.url,
                limits: SystemOneLimits {
                    max_body_bytes: None,
                    state_budget: self.max_state_tokens,
                },
            },
            Format::ChatCompletions | Format::Anthropic => ProviderRuntime::OpenAiCompatible {
                dialect: OpenAiCompatibleDialect::Declared {
                    lenient_tool_calls: self.tool_calls == ToolCalls::Lenient,
                    thinking,
                },
                default_api_base: &self.url,
                catalog_construction: CatalogConstruction::Runtime,
            },
        };
        ProviderDescriptor {
            runtime,
            name: id,
            display_name: name,
            auth_modes: auth_modes.collect::<Vec<_>>().leak(),
            model_source: match model_refresh {
                Some(_) => ProviderModelSource::CachedProviderModels,
                None => ProviderModelSource::StaticCatalog,
            },
            model_refresh,
            model_id_codec: match &self.model_prefix {
                Some(prefix) => ModelIdCodec::Prefixed(prefix),
                None if self.models_by_maker => ModelIdCodec::ByMaker,
                None => ModelIdCodec::Plain,
            },
            metadata_upstream: &self.catalog,
            login_entry: self.login_entry.as_deref(),
            prices: self.prices.as_ref().map(|Call(prices)| PriceSource {
                catalog: &prices.catalog,
                prefix: &prices.prefix,
            }),
            catalog_lookup: CatalogLookupMode::Slug,
            bound_endpoint: None,
            openai_compatible_api,
            catalog_reasoning: match thinking {
                Some(DeclaredThinking::Levels(levels)) => CatalogReasoningPolicy::Levels(levels),
                Some(DeclaredThinking::Effort(effort)) if effort.off_as_none => {
                    CatalogReasoningPolicy::OffAsNone
                }
                _ => CatalogReasoningPolicy::ExactAdvertised,
            },
            default_model: self.default_model.as_deref(),
        }
    }
}

fn missing(what: &str, login: &str, env: &str) -> &'static str {
    format!("missing {what}; run /login {login} in the TUI or set {env} as a CI/dev override")
        .leak()
}

#[cfg(test)]
#[path = "provider_files_tests.rs"]
mod tests;
