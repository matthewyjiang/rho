//! Prompt-cache miss detection and session re-bill totals for the interactive TUI.
//!
//! One completed model call is one sample. The SDK already names that boundary
//! with `rho_sdk::RunEvent::ModelCallCompleted`, which it emits only
//! for the attempt that actually returned output, so failed and retried
//! attempts never reach this tracker and no retry bookkeeping is needed here.
//!
//! Each sample is compared to the previous one: prompt tokens that the previous
//! request already established as a prefix, but that this request did not read
//! from cache, were re-billed. `/info` reads the totals through
//! [`CacheStatsTracker::rebilled`].

use rho_providers::model::{ModelMetadata, ModelUsage};

use crate::{cache_warm::CACHE_MISS_NOISE_FLOOR_TOKENS, usage::pricing::cost_component};

/// Session-level tokens and dollars re-billed by counted cache misses.
///
/// `/info` copies this snapshot and renders nothing while `miss_count` is zero.
/// `extra_cost_usd_micros` only sums priced misses; [`Self::unpriced_miss_count`]
/// is how the row marks that dollar figure as partial.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct CacheRebilled {
    pub missed_tokens: u64,
    pub miss_count: u64,
    pub extra_cost_usd_micros: u64,
    pub unpriced_miss_count: u64,
}

/// In-memory miss detector for the main-agent request stream.
///
/// Holds the previous completed request's prompt size, the usage delta reported
/// for the in-flight one, and the session re-bill totals shown by `/info`.
#[derive(Default)]
pub(super) struct CacheStatsTracker {
    previous_prompt_tokens: Option<u64>,
    /// Latest per-step usage delta, consumed by the next completed model call.
    ///
    /// Taken (not copied) at record time so a request that never reported usage
    /// cannot be sampled twice from a stale delta.
    reported_usage: Option<ModelUsage>,
    rebilled: CacheRebilled,
}

impl CacheStatsTracker {
    /// Hold the latest per-step usage delta for the in-flight request.
    pub(super) fn usage_updated(&mut self, step_delta: &ModelUsage) {
        self.reported_usage = Some(step_delta.clone());
    }

    /// Sample one completed model call against the previous one. A call that
    /// never reported usage is not sampled.
    pub(super) fn record_request(&mut self, metadata: Option<&ModelMetadata>) {
        let Some(usage) = self.reported_usage.take() else {
            return;
        };
        let Some(prompt_tokens) = usage.inclusive_prompt_tokens().filter(|tokens| *tokens > 0)
        else {
            return;
        };
        let previous = self.previous_prompt_tokens.replace(prompt_tokens);
        if let Some(previous) = previous.filter(|_| reports_cache(&usage)) {
            self.count_miss(&usage, prompt_tokens, previous, metadata);
        }
    }

    /// Compaction rewrites the prompt prefix, so the next request has nothing
    /// to hit. Session totals stay.
    pub(super) fn prompt_prefix_reset(&mut self) {
        self.previous_prompt_tokens = None;
        self.reported_usage = None;
    }

    /// Clear everything. Matches `/clear`, tree checkout, and new session.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn rebilled(&self) -> &CacheRebilled {
        &self.rebilled
    }

    fn count_miss(
        &mut self,
        usage: &ModelUsage,
        prompt_tokens: u64,
        previous_prompt_tokens: u64,
        metadata: Option<&ModelMetadata>,
    ) {
        let cache_read = usage.cache_read_tokens.unwrap_or(0);
        // A shrunken prompt can only re-bill what it actually sent.
        let missed = previous_prompt_tokens
            .min(prompt_tokens)
            .saturating_sub(cache_read);
        if missed <= CACHE_MISS_NOISE_FLOOR_TOKENS {
            return;
        }

        let extra_cost = extra_cost_usd_micros(missed, prompt_tokens, usage, metadata);
        self.rebilled.missed_tokens = self.rebilled.missed_tokens.saturating_add(missed);
        self.rebilled.miss_count = self.rebilled.miss_count.saturating_add(1);
        match extra_cost {
            Some(cost) => {
                self.rebilled.extra_cost_usd_micros =
                    self.rebilled.extra_cost_usd_micros.saturating_add(cost);
            }
            None => {
                self.rebilled.unpriced_miss_count =
                    self.rebilled.unpriced_miss_count.saturating_add(1);
            }
        }
    }
}

/// Whether the provider reports prompt-cache accounting at all.
///
/// Field presence, not a positive count: a provider that never populates these
/// fields (local models, plain OpenAI-compatible hosts) reports zero cache
/// reads on every request and must not be billed a miss for it. A provider that
/// does report cache can legitimately send `Some(0)` on a genuine full miss.
fn reports_cache(usage: &ModelUsage) -> bool {
    usage.cache_read_tokens.is_some() || usage.cache_write_tokens.is_some()
}

fn extra_cost_usd_micros(
    missed: u64,
    prompt_tokens: u64,
    usage: &ModelUsage,
    metadata: Option<&ModelMetadata>,
) -> Option<u64> {
    let cost = metadata?.cost_for_input_tokens(prompt_tokens)?;
    let input = cost.input_micros_per_m?;
    let cache_read = cost.cache_read_micros_per_m?;
    // A missed prefix that is written back into cache is billed at the write
    // rate (1.25x input on Anthropic), not the plain input rate.
    let write = cost.cache_write_micros_per_m.unwrap_or(input);
    let written = usage.cache_write_tokens.unwrap_or(0).min(missed);
    let uncached = missed - written;
    let extra = cost_component(written, Some(write.saturating_sub(cache_read))).saturating_add(
        cost_component(uncached, Some(input.saturating_sub(cache_read))),
    );
    Some(extra.min(u64::MAX as u128) as u64)
}

#[cfg(test)]
#[path = "cache_stats_tests.rs"]
mod tests;
