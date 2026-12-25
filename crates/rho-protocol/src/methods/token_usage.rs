//! What a session's requests used, in tokens.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The tokens a session's requests used, as [`super::SessionEvent::TokenUsage`]
/// reports them. `input_tokens`, `cache_read_tokens` and
/// `cache_write_tokens` count no token twice: together they are what the
/// session's prompts held, whichever way a provider reports them. A count is
/// absent while no request reported it, never 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TokenUsage {
    /// Prompt tokens neither read from the provider's prompt cache nor
    /// written to it. Holds the whole prompt of a request whose provider
    /// reported no cache counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// Tokens the models wrote, reasoning included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    /// Prompt tokens read from the provider's prompt cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    /// Prompt tokens written to the provider's prompt cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// The whole prompts, cached tokens included, of only those requests
    /// whose provider reported cache reads: what `cache_read_tokens` is a
    /// share of. [`Self::cache_hit_percent`] is that share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_prompt_tokens: Option<u64>,
}

impl TokenUsage {
    /// The session's cache hit rate: the percentage of prompt tokens read
    /// from the provider's prompt cache, over the requests whose provider
    /// reported cache reads. `None` when none did, as a rate of 0 would say
    /// the cache was missed.
    pub fn cache_hit_percent(&self) -> Option<f64> {
        let prompts = self.cache_prompt_tokens.filter(|tokens| *tokens > 0)?;
        Some(self.cache_read_tokens? as f64 * 100.0 / prompts as f64)
    }
}
