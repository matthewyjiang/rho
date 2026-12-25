//! Catalog-price estimates for requests whose provider did not report a cost.
//!
//! The statusline and the `/spend` report share this one formula so a live
//! session and the history agree on what a request would have cost.

use rho_providers::model::{ModelMetadata, ModelUsage};

/// Price `usage` at the catalog rates in `metadata`.
///
/// `None` means there is no catalog price for the model at this prompt size.
/// `Some(0)` is a real zero, such as a free model. A missing per-token rate
/// (commonly cache reads) prices that component at zero.
pub(crate) fn catalog_cost_usd_micros(usage: &ModelUsage, metadata: &ModelMetadata) -> Option<u64> {
    catalog_estimate(usage, metadata).map(CatalogEstimate::saturating_micros)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CatalogEstimate {
    pub micros: u128,
    pub incomplete: bool,
    pub has_priced_tokens: bool,
}

impl CatalogEstimate {
    pub fn saturating_micros(self) -> u64 {
        u64::try_from(self.micros).unwrap_or(u64::MAX)
    }
}

/// Prompt tokens neither read from the prompt cache nor written to it: what
/// is billed as input, and what clients show as such.
///
/// Always derived from the inclusive prompt size. Preferring `input_tokens`
/// when Some drops mute turns after a later cache split: accumulated
/// `input_tokens` holds only the split remainder.
pub(super) fn uncached_prompt_tokens(usage: &ModelUsage) -> Option<u64> {
    usage.inclusive_prompt_tokens().map(|prompt| {
        prompt
            .saturating_sub(usage.cache_read_tokens.unwrap_or_default())
            .saturating_sub(usage.cache_write_tokens.unwrap_or_default())
    })
}

pub(super) fn catalog_estimate(
    usage: &ModelUsage,
    metadata: &ModelMetadata,
) -> Option<CatalogEstimate> {
    let inclusive = usage.inclusive_prompt_tokens().unwrap_or_default();
    let input = uncached_prompt_tokens(usage).unwrap_or_default();
    let cost = metadata.cost_for_input_tokens(inclusive)?;
    let components = [
        (Some(input), cost.input_micros_per_m),
        (usage.output_tokens, cost.output_micros_per_m),
        (usage.cache_read_tokens, cost.cache_read_micros_per_m),
        (usage.cache_write_tokens, cost.cache_write_micros_per_m),
    ];
    let mut micros = 0u128;
    let mut incomplete = usage.input_tokens != Some(input);
    let mut has_priced_tokens = false;
    for (tokens, rate) in components {
        incomplete |= tokens.is_none() || (tokens != Some(0) && rate.is_none());
        let tokens = tokens.unwrap_or_default();
        has_priced_tokens |= tokens > 0 && rate.is_some();
        micros += cost_component(tokens, rate);
    }
    Some(CatalogEstimate {
        micros,
        incomplete,
        has_priced_tokens,
    })
}

/// Dollars for `tokens` at a per-million rate; a missing rate is free.
pub(crate) fn cost_component(tokens: u64, micros_per_million: Option<u64>) -> u128 {
    tokens as u128 * micros_per_million.unwrap_or_default() as u128 / 1_000_000
}

/// `usage` less `baseline`, field by field: what a cumulative count gained
/// since the baseline was taken.
pub(crate) fn usage_difference(usage: &ModelUsage, baseline: Option<&ModelUsage>) -> ModelUsage {
    let baseline = baseline.cloned().unwrap_or_default();
    ModelUsage {
        input_tokens: subtract_optional(usage.input_tokens, baseline.input_tokens),
        output_tokens: subtract_optional(usage.output_tokens, baseline.output_tokens),
        cache_read_tokens: subtract_optional(usage.cache_read_tokens, baseline.cache_read_tokens),
        cache_write_tokens: subtract_optional(
            usage.cache_write_tokens,
            baseline.cache_write_tokens,
        ),
        total_tokens: subtract_optional(usage.total_tokens, baseline.total_tokens),
        context_window: usage.context_window,
        cost_usd_micros: subtract_optional(usage.cost_usd_micros, baseline.cost_usd_micros),
    }
}

fn subtract_optional(value: Option<u64>, baseline: Option<u64>) -> Option<u64> {
    value.map(|value| value.saturating_sub(baseline.unwrap_or_default()))
}
