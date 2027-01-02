//! Built-in providers, read from `providers/*.star`.
use std::{collections::BTreeMap, sync::LazyLock};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use rho_script::{
    language::{
        Account, ApiKey, BrowserKey, Effort, Format, Level, Limits, Login, PastThinking, Provider,
        ToolCalls,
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
    auth::account_token::{AccountSignIn, KeyTrade},
    openai_compatible_dialect::OpenAiCompatibleDialect,
    protocol::openai_chat::ChatReasoningReplay,
    provider_limits::ProviderLimits,
    provider_script::ProviderFunction,
    reasoning::ReasoningLevel,
    system_one::SystemOneLimits,
};

const FILES: &[(&str, &str)] = &[
    (
        "github-copilot.star",
        include_str!("../providers/github-copilot.star"),
    ),
    (
        "kimi-code.star",
        include_str!("../providers/kimi-code.star"),
    ),
    ("meta.star", include_str!("../providers/meta.star")),
    ("minimax.star", include_str!("../providers/minimax.star")),
    ("mistral.star", include_str!("../providers/mistral.star")),
    ("moonshot.star", include_str!("../providers/moonshot.star")),
    ("opencode.star", include_str!("../providers/opencode.star")),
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

fn declared(provider: &str) -> Option<&'static Declared> {
    DECLARED.iter().find(|declared| declared.id == provider)
}

/// The key page that the file of `provider` names, for one declared in a file.
pub fn key_page(provider: &str) -> Option<KeyPage> {
    declared(provider)?
        .logins
        .iter()
        .find_map(|login| match login {
            Login::ApiKey(ApiKey { page, hint, .. }) => Some(KeyPage {
                url: page.as_deref()?,
                hint: hint.as_deref(),
            }),
            Login::BrowserKey(_) | Login::Account(_) => None,
        })
}

/// The API keys that files declare, each with its provider's id.
fn api_keys() -> impl Iterator<Item = (&'static str, &'static ApiKey)> {
    DECLARED.iter().flat_map(|provider| {
        provider.logins.iter().filter_map(|login| match login {
            Login::ApiKey(key) => Some((provider.id.as_str(), key)),
            Login::BrowserKey(_) | Login::Account(_) => None,
        })
    })
}

fn api_key_auth(provider: &str) -> String {
    format!("{provider}-api-key")
}

/// What a file calls the sign-in method `auth`, if it has its own words.
pub(crate) fn login_method_name(auth: &str) -> Option<&'static str> {
    let mut logins = DECLARED
        .iter()
        .flat_map(|provider| provider.logins.iter().map(move |login| (provider, login)));
    logins.find_map(|(provider, login)| match login {
        Login::ApiKey(key) if api_key_auth(&provider.id) == auth => key.method.as_deref(),
        Login::Account(account) if account.id == auth => account.method.as_deref(),
        Login::ApiKey(_) | Login::BrowserKey(_) | Login::Account(_) => None,
    })
}

/// Other auth profiles whose API key also works for `auth`.
///
/// Login offers a sibling's stored key instead of asking for it again. Each
/// profile still stores its own copy, so a provider's models appear only
/// after the user logs in to that provider.
pub(crate) fn shared_api_key_auths(auth: &str) -> impl Iterator<Item = String> + '_ {
    api_keys()
        .filter_map(|(provider, key)| Some((provider, key.shared_with.as_deref()?)))
        .flat_map(|(one, other)| [(one, other), (other, one)])
        .filter(move |(provider, _)| api_key_auth(provider) == auth)
        .map(|(_, sibling)| api_key_auth(sibling))
}

/// The extension that declares `provider`, which names a shared `/login` entry.
pub(crate) fn extension_name(provider: &str) -> Option<&'static str> {
    Some(&declared(provider)?.extension)
}

/// The headers that `provider` wants with every request.
pub(crate) fn request_headers(provider: &str) -> HeaderMap {
    let headers = declared(provider).map(|provider| fixed_headers(&provider.headers, None));
    headers.map_or_else(HeaderMap::new, |it| it.expect("read() checked them"))
}

/// A file's `headers`, with `{version}` and `{token}` filled in.
pub(crate) fn fixed_headers(
    headers: &BTreeMap<String, String>,
    token: Option<&str>,
) -> anyhow::Result<HeaderMap> {
    let filled = |(name, value): (&String, &String)| {
        let value = value.replace("{version}", crate::rho_version());
        let value = value.replace("{token}", token.unwrap_or("{token}"));
        Ok((
            HeaderName::from_bytes(name.as_bytes())?,
            HeaderValue::from_str(&value)?,
        ))
    };
    headers.iter().map(filled).collect()
}

/// The header in which `provider` wants the conversation's id.
pub(crate) fn session_header(provider: &str) -> Option<&'static str> {
    declared(provider)?.session_header.as_deref()
}

pub(crate) static LIMITS: LazyLock<Vec<ProviderLimits>> = LazyLock::new(|| {
    let read = |provider: &'static Declared| {
        let Call(Limits { url, read }) = provider.limits.as_ref()?;
        Some(ProviderLimits {
            provider: PROVIDERS.iter().find(|known| known.name == provider.id)?,
            url,
            read: ProviderFunction::new(read, provider.file),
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
        if let Some(header) = &provider.session_header {
            HeaderName::from_bytes(header.as_bytes())?;
        }
        fixed_headers(&provider.headers, None)?;
        for login in &provider.logins {
            if let Login::Account(Account {
                key: Some(Call(key)),
                ..
            }) = login
            {
                anyhow::ensure!(
                    key.url.starts_with("https://"),
                    "keys need an https address"
                );
                fixed_headers(&key.headers, None)?;
            }
        }
        Ok(Declared {
            extension: extension.name.clone(),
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
    extension: String,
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
        let (name, id) = (self.name.as_ref().unwrap_or(&self.extension), &self.id);
        let auth_modes = self.logins.iter().map(|login| match login {
            Login::ApiKey(ApiKey { env, label, .. }) => {
                let label = label
                    .as_deref()
                    .unwrap_or_else(|| format!("{name} API key").leak());
                AuthMode {
                    id: api_key_auth(id).leak(),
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
                label,
                method: _,
                client_id,
                scope,
                device,
                token,
                key,
            }) => {
                let known_as = label.as_ref().unwrap_or(name);
                let label = label
                    .as_deref()
                    .unwrap_or_else(|| format!("{name} OAuth").leak());
                // Two accounts of one provider are kept apart: "meta-muse" of
                // "meta" is "provider:meta:muse".
                let own = login_id.strip_prefix(&format!("{id}-"));
                AuthMode {
                    id: login_id,
                    login_label: label,
                    auth_kind: ProviderAuthKind::Account(Box::leak(Box::new(AccountSignIn {
                        name: known_as,
                        id: login_id,
                        env_var: env,
                        account: format!("provider:{id}:{}", own.unwrap_or("tokens")).leak(),
                        missing_message: missing(&format!("{label} credentials"), login_id, env),
                        client_id,
                        scope: scope.as_deref(),
                        device_url: device,
                        token_url: token,
                        key: key.as_ref().map(|Call(key)| KeyTrade {
                            key,
                            read: ProviderFunction::new(&key.read, self.file),
                        }),
                    }))),
                }
            }
        });
        let (model_refresh, openai_compatible_api) = match self.format {
            Format::ChatCompletions => (
                Some(if self.skip_free_models {
                    ProviderModelRefreshKind::OpenAiCompatiblePaid
                } else {
                    ProviderModelRefreshKind::OpenAiCompatible
                }),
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
                    past_thinking: match self.past_thinking {
                        PastThinking::ReasoningContent => ChatReasoningReplay::ReasoningContent,
                        PastThinking::Content => ChatReasoningReplay::ThinkingPart,
                    },
                },
                default_api_base: &self.url,
                catalog_construction: if self.formats_by_model {
                    CatalogConstruction::PreferModelsDevNpm
                } else {
                    CatalogConstruction::Runtime
                },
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
                Some(DeclaredThinking::Levels(levels)) if levels.is_empty() => {
                    CatalogReasoningPolicy::NotConfigurable
                }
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
