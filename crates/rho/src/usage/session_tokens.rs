//! Token counts of a session's requests, as clients show them beside its
//! cost.

use rho_protocol::TokenUsage;
use rho_providers::model::ModelUsage;

/// The tokens one request used. Providers disagree on whether the prompt
/// they report includes its cached part, and some report no cache at all, so
/// uncached input is the whole prompt less its cached parts, as
/// [`catalog_cost_usd_micros`](super::pricing::catalog_cost_usd_micros) bills
/// it.
pub(crate) fn request_tokens(usage: &ModelUsage) -> TokenUsage {
    let prompt = usage.inclusive_prompt_tokens();
    let mut tokens = TokenUsage::default();
    tokens.input_tokens = prompt.map(|prompt| {
        prompt
            .saturating_sub(usage.cache_read_tokens.unwrap_or_default())
            .saturating_sub(usage.cache_write_tokens.unwrap_or_default())
    });
    tokens.output_tokens = usage.output_tokens;
    tokens.cache_read_tokens = usage.cache_read_tokens;
    tokens.cache_write_tokens = usage.cache_write_tokens;
    tokens.cache_prompt_tokens = usage.cache_read_tokens.and(prompt);
    tokens
}

/// Each count of `left` and `right` put together with `join`; one only one
/// of them has stays as it is.
pub(crate) fn join_tokens(
    left: TokenUsage,
    right: TokenUsage,
    join: fn(u64, u64) -> u64,
) -> TokenUsage {
    let mut joined = TokenUsage::default();
    joined.input_tokens = join_counts(left.input_tokens, right.input_tokens, join);
    joined.output_tokens = join_counts(left.output_tokens, right.output_tokens, join);
    joined.cache_read_tokens = join_counts(left.cache_read_tokens, right.cache_read_tokens, join);
    joined.cache_write_tokens =
        join_counts(left.cache_write_tokens, right.cache_write_tokens, join);
    joined.cache_prompt_tokens =
        join_counts(left.cache_prompt_tokens, right.cache_prompt_tokens, join);
    joined
}

pub(crate) fn join_counts(
    left: Option<u64>,
    right: Option<u64>,
    join: fn(u64, u64) -> u64,
) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(join(left, right)),
        (only, None) | (None, only) => only,
    }
}

#[cfg(test)]
#[path = "session_tokens_tests.rs"]
mod tests;
