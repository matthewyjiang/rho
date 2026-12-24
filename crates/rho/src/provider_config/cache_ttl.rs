//! How long each provider keeps a prompt cached.

use std::time::Duration;

use rho_providers::provider::CliProxyApi;

use super::{ConfigError, ProviderConfigs};

impl ProviderConfigs {
    /// Prompt-cache TTL assumed of a provider none is known for
    /// ([`Self::prompt_cache_ttl`]).
    ///
    /// Receipt: the shortest documented one, Anthropic's.
    pub(crate) const DEFAULT_PROMPT_CACHE_TTL: Duration = Self::ANTHROPIC_PROMPT_CACHE_TTL;

    /// Prompt-cache TTL on Anthropic's own API (`anthropic`).
    ///
    /// Receipt: Anthropic's prompt-caching guide keeps an `ephemeral` prefix,
    /// which is what Rho asks for, 5 minutes after its latest use.
    const ANTHROPIC_PROMPT_CACHE_TTL: Duration = Duration::from_secs(300);

    /// Prompt-cache TTL behind CLIProxyAPI (`cliproxyapi`).
    ///
    /// Receipt: v8.1.37 asks Anthropic for `1h` where it signs in to Claude
    /// with an account. It asks for 5 minutes with an API key, and its
    /// `cache-ttl` changes both: `prompt_cache_ttl` says so to Rho. In one
    /// usage ledger, Claude prefixes were read again after 55 to 59.5 minutes
    /// in 97% of 100 requests, and after 62 to 120 in 9% of 435. Those of
    /// `gpt-6.3-astra` were after 30 to 59.5 minutes in 17 of 18.
    const CLIPROXYAPI_PROMPT_CACHE_TTL: Duration = Duration::from_secs(60 * 60);

    /// Prompt-cache TTL on OpenAI's own API (`openai`).
    ///
    /// Receipt: OpenAI's prompt-caching guide keeps GPT-5.6+ prefixes at least
    /// 30 minutes after the latest write or reuse (`prompt_cache_options.ttl`
    /// defaults to `30m`), and earlier models default to `24h` retention
    /// outside Zero Data Retention orgs, typically about 30 minutes. A ZDR org's
    /// `in_memory` entries (5-10 minutes) make the first ping miss, which halts
    /// warming.
    pub(crate) const OPENAI_PROMPT_CACHE_TTL: Duration = Duration::from_secs(30 * 60);

    /// Prompt-cache TTL on the ChatGPT sign-in (`openai-codex`).
    ///
    /// An observation, not a promise by the provider: OpenAI documents cache
    /// lifetimes for its API only, and the open-source Codex CLI names none for
    /// the requests it sends by default.
    pub(crate) const OPENAI_CODEX_PROMPT_CACHE_TTL: Duration = Duration::from_secs(60);

    /// Prompt-cache TTL known for `provider`: its host's configured value,
    /// else the provider's documented or observed lifetime. `None` when
    /// nothing says.
    pub(crate) fn prompt_cache_ttl(&self, provider: &str) -> Option<Duration> {
        let configured = self
            .host(provider)
            .and_then(|endpoint| endpoint.prompt_cache_ttl);
        configured.or(match provider {
            "anthropic" => Some(Self::ANTHROPIC_PROMPT_CACHE_TTL),
            "openai" => Some(Self::OPENAI_PROMPT_CACHE_TTL),
            "openai-codex" => Some(Self::OPENAI_CODEX_PROMPT_CACHE_TTL),
            CliProxyApi::NAME => Some(Self::CLIPROXYAPI_PROMPT_CACHE_TTL),
            _ => None,
        })
    }

    /// [`Self::prompt_cache_ttl`], else the one Rho assumes.
    pub(crate) fn resolved_prompt_cache_ttl(&self, provider: &str) -> Duration {
        self.prompt_cache_ttl(provider)
            .unwrap_or(Self::DEFAULT_PROMPT_CACHE_TTL)
    }
}

/// Parses a humantime duration such as `"5m"` or `"1h"`. Zero is rejected:
/// a host that does not cache should leave the key unset.
pub(super) fn parse_prompt_cache_ttl(field: &str, ttl: &str) -> Result<Duration, ConfigError> {
    match humantime::parse_duration(ttl) {
        Ok(parsed) if parsed.is_zero() => Err(ConfigError::at(field, "must be greater than zero")),
        Ok(parsed) => Ok(parsed),
        // Not the parser's own words: they quote the value.
        Err(_) => Err(ConfigError::at(
            field,
            "must be a duration like \"5m\" or \"1h\"",
        )),
    }
}

pub(super) fn persisted_ttl(ttl: Duration) -> String {
    humantime::format_duration(ttl).to_string()
}
