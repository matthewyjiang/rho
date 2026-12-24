use std::{collections::hash_map::DefaultHasher, hash::Hasher, io::Write};

use crate::model::{
    context::{estimate_context_tokens, estimate_messages_tokens},
    Message, ModelIdentity, ModelUsage, ToolSpec,
};

/// Current context size, calibrated against a successful provider request when available.
///
/// Calibration is session-local and is not persisted. It applies only while the
/// measured conversation remains an unchanged prefix with the same provider,
/// tools, and request-only context. Subsequent messages contribute their local
/// estimate, not cumulative run usage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ContextEstimate {
    estimated_tokens: u64,
    provider_reported_tokens: Option<u64>,
    provider_request_estimated_tokens: Option<u64>,
    reported_context_window: Option<u64>,
}

impl ContextEstimate {
    /// Builds an uncalibrated estimate, for example before a resumed session's first report.
    pub const fn from_estimated_tokens(estimated_tokens: u64) -> Self {
        Self {
            estimated_tokens,
            provider_reported_tokens: None,
            provider_request_estimated_tokens: None,
            reported_context_window: None,
        }
    }

    /// Provider-neutral estimate of the current messages, tools, and request overhead.
    pub const fn estimated_tokens(self) -> u64 {
        self.estimated_tokens
    }

    /// Latest measured prompt size plus locally estimated append-only additions.
    pub fn tokens(self) -> u64 {
        match (
            self.provider_reported_tokens,
            self.provider_request_estimated_tokens,
        ) {
            (Some(reported), Some(estimated)) => {
                reported.saturating_add(self.estimated_tokens.saturating_sub(estimated))
            }
            _ => self.estimated_tokens,
        }
    }

    /// Inclusive prompt tokens from the last applicable successful request, not a run total.
    pub const fn provider_reported_tokens(self) -> Option<u64> {
        self.provider_reported_tokens
    }

    /// Local estimate of that exact request, including its tool schemas.
    pub const fn provider_request_estimated_tokens(self) -> Option<u64> {
        self.provider_request_estimated_tokens
    }

    pub const fn reported_context_window(self) -> Option<u64> {
        self.reported_context_window
    }

    /// Converts a model-token target into a conservative local-estimator budget.
    ///
    /// Uses the larger of the current and measured request's token ratios, rounds
    /// down, and never enlarges the target. This is a sizing heuristic, not a
    /// tokenizer guarantee for replacement text with a different token distribution.
    pub fn estimated_budget(self, target_tokens: u64) -> u64 {
        let scale = |estimated: u64, measured: u64| {
            if measured <= estimated {
                target_tokens
            } else {
                ((u128::from(target_tokens) * u128::from(estimated)) / u128::from(measured)) as u64
            }
        };
        let current = scale(self.estimated_tokens, self.tokens());
        match (
            self.provider_request_estimated_tokens,
            self.provider_reported_tokens,
        ) {
            (Some(estimated), Some(measured)) => current.min(scale(estimated, measured)),
            _ => current,
        }
    }
}

/// A request anchor contains no conversation copy. Fingerprints validate the raw
/// prefix, including replay metadata and tool schemas, after history replacements.
/// The separately cached source must also match for calibration to apply.
#[derive(Clone, Debug)]
struct Baseline {
    identity: ModelIdentity,
    message_count: usize,
    fingerprint: u64,
    estimate: ContextEstimate,
}

#[derive(Clone, Debug)]
pub(crate) struct ContextAccounting {
    baseline: Option<Baseline>,
    /// The immutable source associated with current accounting and its baseline.
    /// Source changes invalidate calibration independently of the raw prefix.
    source: Vec<Message>,
    current: ContextEstimate,
    current_messages: Option<usize>,
    history_fingerprint: HistoryFingerprint,
    tools_fingerprint: u64,
    request_overhead_tokens: u64,
}

impl ContextAccounting {
    pub(crate) fn new(history: &[Message], tools: &[ToolSpec]) -> Self {
        Self {
            baseline: None,
            source: Vec::new(),
            current: ContextEstimate::from_estimated_tokens(estimate_context_tokens(
                history, tools,
            )),
            current_messages: Some(history.len()),
            history_fingerprint: HistoryFingerprint::new(history),
            tools_fingerprint: fingerprint(&[], tools),
            request_overhead_tokens: estimate_context_tokens(&[], tools),
        }
    }

    /// Revalidate request metadata without scanning or hashing message history.
    pub(crate) fn current(
        &mut self,
        tools: &[ToolSpec],
        identity: &ModelIdentity,
    ) -> ContextEstimate {
        let tools_fingerprint = fingerprint(&[], tools);
        if tools_fingerprint != self.tools_fingerprint {
            let request_overhead_tokens = estimate_context_tokens(&[], tools);
            self.current.estimated_tokens = self
                .current
                .estimated_tokens
                .saturating_sub(self.request_overhead_tokens)
                .saturating_add(request_overhead_tokens);
            self.request_overhead_tokens = request_overhead_tokens;
            self.tools_fingerprint = tools_fingerprint;
            self.publish(ContextEstimate::from_estimated_tokens(
                self.current.estimated_tokens,
            ));
        } else if self
            .baseline
            .as_ref()
            .is_some_and(|baseline| baseline.identity != *identity)
        {
            self.publish(ContextEstimate::from_estimated_tokens(
                self.current.estimated_tokens,
            ));
        }
        self.current
    }

    /// The estimate as last accounted, without revalidating request metadata.
    pub(crate) const fn latest(&self) -> ContextEstimate {
        self.current
    }

    /// SDK working history is append-only between explicit replacements. Reuse
    /// its measured prefix and count only new messages. Host-proposed histories
    /// must use `estimate` instead; equal length does not prove equal content.
    /// Shorter or rewritten working histories must use `replace`.
    /// Counts refer to raw history; unchanged request-only context is already
    /// included in the cached total and is not counted again on append.
    pub(crate) fn advance(
        &mut self,
        history: &[Message],
        source: &[Message],
        tools: &[ToolSpec],
        identity: &ModelIdentity,
    ) -> ContextEstimate {
        if source != self.source {
            self.replace(history, source, tools, identity);
            return self.current;
        }
        self.current(tools, identity);
        match self.current_messages {
            Some(count) => {
                for message in &history[count..] {
                    self.append(message);
                }
            }
            None => {
                self.publish(self.estimate(history, source, tools, identity));
                self.current_messages = Some(history.len());
                self.history_fingerprint = HistoryFingerprint::new(history);
            }
        }
        self.current
    }

    /// Replacements may alter old messages, including equal-sized ones.
    pub(crate) fn replace(
        &mut self,
        history: &[Message],
        source: &[Message],
        tools: &[ToolSpec],
        identity: &ModelIdentity,
    ) {
        self.publish(self.estimate(history, source, tools, identity));
        if source != self.source {
            self.source = source.to_vec();
        }
        self.current_messages = Some(history.len());
        self.history_fingerprint = HistoryFingerprint::new(history);
        self.tools_fingerprint = fingerprint(&[], tools);
        self.request_overhead_tokens = estimate_context_tokens(&[], tools);
    }

    pub(crate) fn estimate(
        &self,
        history: &[Message],
        source: &[Message],
        tools: &[ToolSpec],
        identity: &ModelIdentity,
    ) -> ContextEstimate {
        let mut estimate = ContextEstimate::from_estimated_tokens(
            estimate_context_tokens(history, tools)
                .saturating_add(estimate_messages_tokens(source)),
        );
        if let Some(baseline) = &self.baseline {
            if source == self.source
                && baseline.identity == *identity
                && history.len() >= baseline.message_count
                && fingerprint(&history[..baseline.message_count], tools) == baseline.fingerprint
            {
                estimate.provider_reported_tokens = baseline.estimate.provider_reported_tokens;
                estimate.provider_request_estimated_tokens =
                    baseline.estimate.provider_request_estimated_tokens;
                estimate.reported_context_window = baseline.estimate.reported_context_window;
            }
        }
        estimate
    }

    fn publish(&mut self, estimate: ContextEstimate) {
        // A mismatched prefix must not become applicable again after a later edit.
        if estimate.provider_reported_tokens.is_none() {
            self.baseline = None;
        }
        self.current = estimate;
    }

    pub(crate) fn record(
        &mut self,
        history: &[Message],
        source: &[Message],
        tools: &[ToolSpec],
        identity: ModelIdentity,
        usage: &ModelUsage,
        request_estimate: ContextEstimate,
    ) {
        let Some(reported) = usage.inclusive_prompt_tokens() else {
            return;
        };
        debug_assert_eq!(self.current_messages, Some(history.len()));
        let estimate = ContextEstimate {
            estimated_tokens: request_estimate.estimated_tokens(),
            provider_reported_tokens: Some(reported),
            provider_request_estimated_tokens: Some(request_estimate.estimated_tokens()),
            reported_context_window: usage.context_window,
        };
        self.baseline = Some(Baseline {
            identity,
            message_count: history.len(),
            // advance/replace accounted for this immutable request before it ran.
            fingerprint: self.history_fingerprint.with_tools(tools),
            estimate,
        });
        if source != self.source {
            self.source = source.to_vec();
        }
        self.current = estimate;
        self.current_messages = Some(history.len());
        self.tools_fingerprint = fingerprint(&[], tools);
        self.request_overhead_tokens = estimate_context_tokens(&[], tools);
    }

    pub(crate) fn invalidate(&mut self) {
        self.baseline = None;
        self.current = ContextEstimate::from_estimated_tokens(self.current.estimated_tokens);
        self.current_messages = None;
    }

    pub(crate) fn append(&mut self, message: &Message) {
        self.history_fingerprint.append(message);
        self.current_messages = self.current_messages.map(|count| count + 1);
        self.current.estimated_tokens = self
            .current
            .estimated_tokens
            .saturating_add(crate::model::context::estimate_message_tokens(message));
    }
}

fn fingerprint(history: &[Message], tools: &[ToolSpec]) -> u64 {
    HistoryFingerprint::new(history).with_tools(tools)
}

/// Append-only JSON message stream. Newlines frame messages without a closing
/// array delimiter that would have to be removed before the next append.
#[derive(Clone, Debug)]
struct HistoryFingerprint(DefaultHasher);

impl HistoryFingerprint {
    fn new(history: &[Message]) -> Self {
        let mut fingerprint = Self(DefaultHasher::new());
        for message in history {
            fingerprint.append(message);
        }
        fingerprint
    }

    fn append(&mut self, message: &Message) {
        serde_json::to_writer(&mut *self, message).expect("provider messages are serializable");
        self.0.write(b"\n");
    }

    fn with_tools(&self, tools: &[ToolSpec]) -> u64 {
        let mut fingerprint = self.clone();
        serde_json::to_writer(&mut fingerprint, tools)
            .expect("tool specifications are serializable");
        fingerprint.0.finish()
    }
}

impl Write for HistoryFingerprint {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.write(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "context_estimate_tests.rs"]
mod tests;
