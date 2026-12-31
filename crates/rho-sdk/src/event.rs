use std::time::Duration;

use crate::{
    model::{ContentBlock, GenerationOutputTokens, ModelUsage, ToolCall},
    tool::{ToolErrorKind, ToolMetadata, ToolOutput, ToolProgress},
    Revision, RunId, SteeringId, ToolCallId,
};

/// Why the current provider attempt was abandoned before a fresh request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProviderStreamResetReason {
    /// The provider returned a malformed normalized assistant response.
    InvalidResponse,
    /// The provider request failed with a retryable error.
    RetryableFailure {
        kind: crate::ProviderErrorKind,
        /// Provider-supplied wait before the next attempt may succeed.
        retry_after: Option<Duration>,
    },
    /// The request exceeded the model context window. The runtime compacts
    /// history and retries the request once.
    ContextOverflow,
}

/// Reason a successful run stopped producing model turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StopReason {
    EndTurn,
    /// The configured model-step budget was exhausted after committing progress.
    MaxSteps,
    /// The final model turn reached the provider's output-token limit, so its
    /// text may be truncated. Progress is committed like [`Self::EndTurn`].
    MaxTokens,
    /// The provider refused or filtered the final model turn. The turn and the
    /// prompt that led to it stay in session history.
    Refusal,
}

impl StopReason {
    /// Run stop reason for a run whose final model turn ended with `reason`.
    pub(crate) fn from_final_turn(reason: Option<crate::model::ModelStopReason>) -> Self {
        match reason {
            None => Self::EndTurn,
            Some(crate::model::ModelStopReason::MaxTokens) => Self::MaxTokens,
            Some(crate::model::ModelStopReason::Refusal) => Self::Refusal,
        }
    }
}

/// Final typed result of a successful run.
#[derive(Clone, Debug, PartialEq)]
pub struct RunOutcome {
    content: Vec<ContentBlock>,
    text: String,
    usage: ModelUsage,
    stop_reason: StopReason,
    revision: Revision,
}

impl RunOutcome {
    pub(crate) fn new(
        content: Vec<ContentBlock>,
        usage: ModelUsage,
        stop_reason: StopReason,
        revision: Revision,
    ) -> Self {
        let text = content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text(text) => Some(text.as_str()),
                ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
            })
            .collect::<Vec<_>>()
            .join("");
        Self {
            content,
            text,
            usage,
            stop_reason,
            revision,
        }
    }

    pub fn content(&self) -> &[ContentBlock] {
        &self.content
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn usage(&self) -> &ModelUsage {
        &self.usage
    }

    pub fn stop_reason(&self) -> StopReason {
        self.stop_reason
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }
}

/// Whether the run waits for a started tool call before its next model step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolExecution {
    /// The run waits for `ToolFinished` before the next model step.
    Attached,
    /// The loop continues; `ToolFinished` for this call arrives after later
    /// `StepStarted` events. Hosts keep the call's card alive until then.
    Detached,
}

/// Structured tool failure included in a completed tool event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolFailure {
    kind: ToolErrorKind,
    message: String,
}

impl ToolFailure {
    pub(crate) fn new(kind: ToolErrorKind, message: String) -> Self {
        Self { kind, message }
    }

    pub fn kind(&self) -> ToolErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

/// Result included in [`RunEvent::ToolFinished`].
///
/// A completed call carries its output even when that output reports failure;
/// use [`Self::is_failure`] for status rather than the variant.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ToolCompletion {
    /// The call produced output, successful or failed (see [`ToolOutput::is_failure`]).
    Completed(ToolOutput),
    /// The call could not complete.
    Failure(ToolFailure),
    Unavailable,
}

impl ToolCompletion {
    /// Output of a completed call; execution errors and unavailable calls have none.
    pub fn output(&self) -> Option<&ToolOutput> {
        match self {
            Self::Completed(output) => Some(output),
            Self::Failure(_) | Self::Unavailable => None,
        }
    }

    /// Canonical result status: completed calls use the output failure flag;
    /// errors and unavailable calls fail.
    pub fn is_failure(&self) -> bool {
        match self {
            Self::Completed(output) => output.is_failure(),
            Self::Failure(_) | Self::Unavailable => true,
        }
    }

    /// The text-only model result. Delivery attaches the output's images.
    pub(crate) fn model_result(&self, name: &str, id: &str) -> crate::model::ToolResult {
        let content = match self {
            Self::Completed(output) => output.content().to_owned(),
            Self::Failure(failure) => failure.message().to_owned(),
            Self::Unavailable => format!("tool '{name}' is unavailable"),
        };
        let status = if self.is_failure() {
            crate::model::ToolResultStatus::Failed
        } else {
            crate::model::ToolResultStatus::Succeeded
        };
        crate::model::ToolResult::new(id, status, content)
    }

    pub(crate) fn from_result(result: Result<ToolOutput, crate::tool::ToolError>) -> Self {
        match result {
            Ok(output) => Self::Completed(output),
            Err(error) => Self::Failure(ToolFailure::new(error.kind(), error.message().to_owned())),
        }
    }
}

/// Provider and request settings that affect model-call performance.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModelCallProfile {
    /// Provider identifier used for this call.
    pub provider: String,
    /// Model identifier used for this call.
    pub model: String,
    /// Reasoning level used for this call.
    pub reasoning: crate::ReasoningLevel,
    /// Requested provider service class, if any.
    pub service_tier: Option<crate::model::ServiceTier>,
}

/// Timing and provider-reported output usage for one model call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelCallMetrics {
    /// Provider-reported aggregate output tokens for this call.
    pub output_tokens: Option<u64>,
    /// Time from the start of the attempt to its first generated event.
    /// Reasoning deltas count as generated output, so a provider that hides
    /// reasoning until the visible answer begins reports that whole wait here.
    pub time_to_first_token: Option<Duration>,
    /// Time from the first generated event until stream completion.
    pub generation_time: Option<Duration>,
    /// Time from the start of the attempt until stream completion.
    ///
    /// Every duration here is scoped to the attempt that produced the returned
    /// output. Discarded attempts and the retry backoff before them are not
    /// counted, so these numbers describe the model rather than retry policy.
    pub total_latency: Duration,
    /// Generation-window output tokens when the provider reported a usable
    /// breakdown. `None` falls back to aggregate [`Self::output_tokens`] via
    /// [`Self::resolved_generation_tokens`]. [`GenerationOutputTokens::Unavailable`]
    /// means the provider produced output that cannot be attributed to the
    /// generation window.
    pub generation_output_tokens: Option<GenerationOutputTokens>,
}

impl ModelCallMetrics {
    /// Output tokens that match the generation timing window.
    ///
    /// `None` [`Self::generation_output_tokens`] falls back to aggregate
    /// [`Self::output_tokens`]. [`GenerationOutputTokens::Unavailable`]
    /// suppresses a count rather than falling back.
    pub fn resolved_generation_tokens(self) -> Option<u64> {
        match self.generation_output_tokens {
            None => self.output_tokens,
            Some(GenerationOutputTokens::Reported(tokens)) => Some(tokens),
            Some(GenerationOutputTokens::Unavailable) => None,
        }
    }

    /// Generation-window tokens divided by generation time.
    ///
    /// Generation time runs from the first generated event to stream end, so
    /// this matches common throughput definitions that exclude time to first
    /// token. Returns `None` when the call never streamed generated output or
    /// when [`Self::resolved_generation_tokens`] is `None`.
    pub fn generation_tokens_per_second(self) -> Option<f64> {
        Self::rate(self.resolved_generation_tokens(), self.generation_time?)
    }

    /// Provider-reported output tokens divided by total attempt latency.
    ///
    /// Total latency includes time to first token, so this is the end-to-end
    /// *response* rate rather than decode/throughput. Prefer
    /// [`Self::generation_tokens_per_second`] for generation-window rates.
    /// This form stays useful when hidden pre-stream work is charged in
    /// `output_tokens` before any event is emitted.
    ///
    /// Host surfaces (statusline average, primary `/info` rate) use generation
    /// throughput; keep this helper for last-call response comparison.
    pub fn response_tokens_per_second(self) -> Option<f64> {
        Self::rate(self.output_tokens, self.total_latency)
    }

    fn rate(tokens: Option<u64>, window: Duration) -> Option<f64> {
        let tokens = tokens?;
        let seconds = window.as_secs_f64();
        (seconds > 0.0).then_some(tokens as f64 / seconds)
    }
}

/// Ordered semantic event emitted during a run.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum RunEvent {
    Started {
        run_id: RunId,
        revision: Revision,
    },
    StepStarted {
        step: usize,
        /// Context accounting for this step's request: history, request-only
        /// context, and tool schemas. [`crate::ContextEstimate::tokens`] is
        /// calibrated against the latest applicable provider report;
        /// [`crate::ContextEstimate::estimated_tokens`] stays provider-neutral.
        context_estimate: crate::ContextEstimate,
    },
    AssistantTextDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    ReasoningSummaryDelta {
        text: String,
    },
    ToolCallUpdated {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    },
    ToolProposed {
        call: ToolCall,
    },
    ToolStarted {
        call_id: ToolCallId,
        name: String,
        metadata: ToolMetadata,
        execution: ToolExecution,
    },
    ToolUpdated {
        call_id: ToolCallId,
        progress: ToolProgress,
    },
    ToolFinished {
        call_id: ToolCallId,
        result: ToolCompletion,
    },
    UsageUpdated {
        usage: ModelUsage,
    },
    ProviderContextUpdated {
        kind: String,
    },
    HostInputRequested {
        request: crate::HostInputRequest,
    },
    /// The run is waiting for compaction. Background work emits no start.
    CompactionStarted {
        trigger: crate::CompactionTrigger,
        message_count: usize,
    },
    /// The replacement was committed. With background compaction this can
    /// arrive without a preceding `CompactionStarted`.
    CompactionCompleted {
        trigger: crate::CompactionTrigger,
        outcome: crate::CompactionOutcome,
    },
    Completed {
        outcome: RunOutcome,
    },
    Cancelled {
        revision: Revision,
    },
    /// Terminal run failure after a cooperative history commit.
    Failed {
        message: String,
        retryability: crate::Retryability,
        revision: Revision,
    },
    /// Accepted steering crossed into conversation history, for the next model
    /// step, or as the run ends when the provider had taken it.
    SteeringApplied {
        ids: Vec<SteeringId>,
    },
    /// Provider details for direct user diagnostics only. This may contain
    /// provider-returned data and must not be added to model context.
    ProviderDiagnostic {
        detail: crate::ProviderDiagnostic,
    },
    /// The current provider attempt was abandoned. Hosts rendering live
    /// deltas must discard that attempt before processing subsequent deltas.
    ProviderStreamReset {
        reason: ProviderStreamResetReason,
        detail: String,
    },
    /// Host input requested by a correlated tool call.
    ToolHostInputRequested {
        call_id: ToolCallId,
        request: crate::HostInputRequest,
    },
    /// Provider-native web search activity observed during a model turn.
    WebSearch {
        detail: String,
    },
    /// A physical provider request failed and will be retried.
    ProviderRequestRetry,
    /// A model call completed with local timing and provider-reported usage.
    ModelCallCompleted {
        profile: ModelCallProfile,
        metrics: ModelCallMetrics,
    },
    /// Provider-native hosted tool activity observed during a model turn.
    ///
    /// `name` is the hosted tool id (for example `x_search`). Distinct from
    /// client-executed tools and from the historical [`RunEvent::WebSearch`]
    /// path.
    HostedToolActivity {
        name: String,
        detail: String,
    },
    /// The provider completed a request on a different service tier.
    ProviderServiceTierFallback {
        requested: crate::model::ServiceTier,
        used: String,
    },
    /// The backend acknowledged a steer inside the current model turn.
    ///
    /// [`RunEvent::SteeringApplied`] still fires when that input crosses into
    /// conversation history: at the turn boundary, or before the run's
    /// terminal event when it ends first.
    SteeringDelivered {
        id: SteeringId,
    },
    /// Internal host input accepted at a runtime checkpoint, not human steering.
    BoundaryInputApplied {
        session_id: crate::SessionId,
        run_id: RunId,
        input: crate::UserInput,
    },
    /// The provider request failed, and the run asks again after `wait`.
    ///
    /// The [`RunEvent::ProviderStreamReset`] that abandons the failed attempt
    /// and says why follows at once. A malformed response is retried without
    /// a wait and sends only the reset. A failed compaction, between its
    /// [`RunEvent::CompactionStarted`] and [`RunEvent::CompactionCompleted`],
    /// sends only this event: it streamed nothing to abandon.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-sdk): move retry, max_retries and wait into ProviderStreamResetReason::RetryableFailure and send RunEvent::ProviderRetryScheduled for compactions alone.
    ///
    /// `RetryableFailure`'s fields are matched exhaustively by hosts, so a
    /// field is a major change; until then the wait has an event of its own.
    ProviderRetryScheduled {
        /// Which retry this is, from 1.
        retry: u32,
        /// The most the request or compaction gets ([`crate::RhoBuilder::provider_max_retries`]).
        max_retries: u32,
        /// How long the run waits before it asks again.
        wait: Duration,
    },
}

#[cfg(test)]
#[path = "event_tests.rs"]
mod tests;
