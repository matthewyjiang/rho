use rho_providers::model::{ContextUsage, ModelMetadata, ModelUsage};
use rho_sdk::model::context::estimate_text_tokens;

use crate::presentation::number::format_token_count;
use crate::usage::pricing::{catalog_cost_usd_micros, usage_difference};

/// Attempt-aware provider usage snapshots for a single run.
///
/// Provider usage is cumulative within the current attempt. Failed attempts keep
/// their already-charged tokens via [`Self::before_attempt`]: what the run
/// used since the step began.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AttemptAwareRunUsage {
    before_step: Option<ModelUsage>,
    before_attempt: Option<ModelUsage>,
    current: Option<ModelUsage>,
}

impl AttemptAwareRunUsage {
    pub(super) fn current(&self) -> Option<&ModelUsage> {
        self.current.as_ref()
    }

    pub(super) fn step_started(&mut self) {
        self.before_step = self.current.clone();
        self.before_attempt = None;
    }

    pub(super) fn attempt_reset(&mut self) {
        self.before_attempt = self
            .current
            .as_ref()
            .map(|usage| usage_difference(usage, self.before_step.as_ref()));
    }

    /// Apply a provider usage snapshot for the active attempt.
    pub(super) fn apply_snapshot(&mut self, usage: ModelUsage) {
        self.current = match &self.before_attempt {
            Some(failed) => {
                let mut combined = None;
                merge_usage(&mut combined, failed.clone());
                merge_usage(&mut combined, usage);
                combined
            }
            None => Some(usage),
        };
    }
}

/// Display-only generation for the in-flight provider stream.
///
/// Quiet hosts (OpenAI-compatible chat) often withhold usage until the final
/// chunk. This estimate meters streamed output so statusline cost can advance
/// during the attempt, then yields as soon as the daemon reports the
/// session's spend, which counts it.
/// It must never enter the durable usage ledger, and it must not restate the
/// prompt as new uncached input: `StepStarted.context_estimate` is the full window, so
/// billing it on submit double-counts history and ignores cache.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct LiveStreamUsageEstimate {
    output_tokens: u64,
}

impl LiveStreamUsageEstimate {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn add_output_text(&mut self, text: &str) {
        self.output_tokens = self
            .output_tokens
            .saturating_add(estimate_text_tokens(text));
    }

    pub(super) fn is_active(&self) -> bool {
        self.output_tokens > 0
    }

    /// What the output streamed so far costs at `metadata`'s prices.
    fn cost_usd_micros(&self, metadata: Option<&ModelMetadata>) -> Option<u64> {
        let usage = ModelUsage {
            output_tokens: self.is_active().then_some(self.output_tokens),
            ..ModelUsage::default()
        };
        estimated_cost_usd_micros(&usage, metadata)
    }
}

/// `main_cost`, the session's main cost as its daemon last reported it, with
/// the estimate of the response under way.
pub(super) fn main_cost_with_live(
    main_cost: Option<u64>,
    live: &LiveStreamUsageEstimate,
    metadata: Option<&ModelMetadata>,
) -> Option<u64> {
    add_optional(main_cost, live.cost_usd_micros(metadata))
}

/// Positive catalog estimate for display, or `None` when unpriced or free.
pub(super) fn estimated_cost_usd_micros(
    usage: &ModelUsage,
    metadata: Option<&ModelMetadata>,
) -> Option<u64> {
    catalog_cost_usd_micros(usage, metadata?).filter(|micros| *micros > 0)
}

/// Compact in/out/cache breakdown for status and attach headers.
pub(super) fn format_usage_token_summary(usage: &ModelUsage) -> Option<String> {
    let mut parts = Vec::new();
    push_token_part(&mut parts, "in", display_input_tokens(usage));
    push_token_part(&mut parts, "out", usage.output_tokens);
    push_token_part(&mut parts, "cache r", usage.cache_read_tokens);
    push_token_part(&mut parts, "cache w", usage.cache_write_tokens);
    (!parts.is_empty()).then(|| format!("tokens {}", parts.join(" · ")))
}

fn display_input_tokens(usage: &ModelUsage) -> Option<u64> {
    usage.input_tokens.or_else(|| {
        let has_cache_split =
            usage.cache_read_tokens.is_some() || usage.cache_write_tokens.is_some();
        (!has_cache_split)
            .then(|| usage.inclusive_prompt_tokens())
            .flatten()
    })
}

fn push_token_part(parts: &mut Vec<String>, label: &str, tokens: Option<u64>) {
    if let Some(tokens) = tokens {
        parts.push(format!("{label} {}", format_token_count(tokens)));
    }
}

/// Effective display window: provider-reported usage window first, then the
/// model catalog's display window. A zeroed window counts as unknown.
pub(super) fn resolved_context_window(
    usage: Option<&ContextUsage>,
    metadata: Option<&ModelMetadata>,
) -> Option<u64> {
    usage
        .and_then(|usage| usage.context_window)
        .filter(|window| *window > 0)
        .or_else(|| metadata.and_then(ModelMetadata::display_context_window))
        .filter(|window| *window > 0)
}

/// Fill percent of `window`; callers only invoke this with a positive window.
pub(super) fn context_fill_percent(tokens: u64, window: u64) -> f64 {
    tokens as f64 * 100.0 / window as f64
}

/// Combine main-session cost with already-aggregated non-main cost (subagents,
/// advisor, and any future extras folded at the call site).
pub(super) fn session_total_cost_usd_micros(
    main_cost_micros: Option<u64>,
    extra_cost_usd_micros: u64,
) -> Option<u64> {
    match (main_cost_micros, extra_cost_usd_micros) {
        (None, 0) => None,
        (main, extra) => Some(main.unwrap_or(0).saturating_add(extra)),
    }
}

#[cfg(test)]
#[path = "usage_cost_tests.rs"]
mod tests;

pub(super) fn merge_usage(total: &mut Option<ModelUsage>, mut usage: ModelUsage) {
    usage.total_tokens = usage.total_tokens.or_else(|| usage_total_tokens(&usage));
    let Some(total) = total.as_mut() else {
        *total = Some(usage);
        return;
    };
    total.input_tokens = add_optional(total.input_tokens, usage.input_tokens);
    total.output_tokens = add_optional(total.output_tokens, usage.output_tokens);
    total.cache_read_tokens = add_optional(total.cache_read_tokens, usage.cache_read_tokens);
    total.cache_write_tokens = add_optional(total.cache_write_tokens, usage.cache_write_tokens);
    total.total_tokens = add_optional(total.total_tokens, usage.total_tokens);
    total.cost_usd_micros = add_optional(total.cost_usd_micros, usage.cost_usd_micros);
    total.context_window = usage.context_window.or(total.context_window);
}

fn usage_total_tokens(usage: &ModelUsage) -> Option<u64> {
    let total = usage
        .inclusive_prompt_tokens()
        .unwrap_or_default()
        .saturating_add(usage.output_tokens.unwrap_or_default());
    (total > 0).then_some(total)
}

fn add_optional(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.saturating_add(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}
