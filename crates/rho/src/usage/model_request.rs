use std::num::NonZeroUsize;

use rho_sdk::{
    model::{ModelEvent, ModelRequest, ModelResponse, ModelStopReason, ModelUsage},
    provider::{
        provider_event_channel, ModelProvider, ModelRequestOptions, ProviderRequestEvent,
        ProviderStreamEvent, ProviderTurnContext,
    },
    ProviderError, ProviderErrorKind, ProviderRequestOutcome, ProviderRequestUsageContext,
    ProviderRequestUsageEvent, ProviderRequestUsageRecording, Retryability,
};

const EVENT_CAPACITY: usize = 16;

/// What rho says when the provider's content filter stopped an answer; the
/// SDK and the providers word that failure the same.
pub(crate) const CONTENT_FILTERED: &str = "the provider's content filter stopped the answer";

/// The failure of a request the provider's content filter stopped, which is
/// never sent again by itself.
pub(crate) fn content_filtered() -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::InvalidResponse,
        CONTENT_FILTERED,
        Retryability::Permanent,
    )
}

/// Whether `error` says so. No error kind does, so the message tells.
pub(crate) fn is_content_filtered(error: &ProviderError) -> bool {
    error.message() == CONTENT_FILTERED
}

/// Executes and durably accounts for a provider request outside the agent loop.
pub(crate) async fn send_recorded(
    provider: &dyn ModelProvider,
    request: ModelRequest<'_>,
    context: ProviderRequestUsageContext,
    recording: ProviderRequestUsageRecording,
) -> Result<(ModelResponse, ModelUsage), ProviderError> {
    send_recorded_observing(provider, request, context, recording, 1, |_| {}).await
}

/// Like [`send_recorded`], with a live observer for stream events. Attempt
/// indexes start at `first_attempt_index`, after earlier physical requests.
///
/// The observer runs on the usage-collection task as each provider event arrives.
/// It must stay cheap: heavy work belongs outside this path. Dropping or ignoring
/// events is fine; the final response and durable usage accounting stay unchanged.
pub(crate) async fn send_recorded_observing(
    provider: &dyn ModelProvider,
    request: ModelRequest<'_>,
    context: ProviderRequestUsageContext,
    recording: ProviderRequestUsageRecording,
    first_attempt_index: usize,
    on_event: impl FnMut(&ProviderStreamEvent) + Send,
) -> Result<(ModelResponse, ModelUsage), ProviderError> {
    let mut next_attempt_index = first_attempt_index;
    send_recorded_with(
        provider,
        RecordedRequest {
            request,
            options: ModelRequestOptions::default(),
            context,
            recording,
        },
        &mut next_attempt_index,
        &mut ModelUsage::default(),
        on_event,
    )
    .await
}

/// One provider request plus how to send and account for it.
pub(crate) struct RecordedRequest<'a> {
    pub(crate) request: ModelRequest<'a>,
    pub(crate) options: ModelRequestOptions,
    pub(crate) context: ProviderRequestUsageContext,
    pub(crate) recording: ProviderRequestUsageRecording,
}

/// Sends `recorded` and records one usage event per physical attempt, indexed
/// from `next_attempt_index`, which is left just past the last one recorded.
/// Callers that send several requests for one operation share the cursor.
/// `reported` gains the usage of every attempt, failed or not, so callers can
/// charge an operation for requests whose error discards the final usage.
pub(crate) async fn send_recorded_with(
    provider: &dyn ModelProvider,
    recorded: RecordedRequest<'_>,
    next_attempt_index: &mut usize,
    reported: &mut ModelUsage,
    mut on_event: impl FnMut(&ProviderStreamEvent) + Send,
) -> Result<(ModelResponse, ModelUsage), ProviderError> {
    let RecordedRequest {
        request,
        options,
        context,
        recording,
    } = recorded;
    let cancellation = request.cancellation.clone();
    let (events, mut receiver) =
        provider_event_channel(NonZeroUsize::new(EVENT_CAPACITY).expect("capacity is nonzero"));
    let provider_call = provider.send_turn_stream(
        request,
        ProviderTurnContext::new(events).with_options(options),
    );
    let collect_usage = async {
        let mut usage = ModelUsage::default();
        let mut failed_attempts = Vec::new();
        let mut refused = false;
        while let Some(event) = receiver.recv_stream_event().await {
            on_event(&event);
            match event {
                ProviderStreamEvent::Model(ModelEvent::Usage(partial)) => {
                    usage = usage.saturating_add(&partial);
                }
                ProviderStreamEvent::Model(ModelEvent::Stopped(reason)) => {
                    refused = reason == ModelStopReason::Refusal;
                }
                ProviderStreamEvent::Model(
                    ModelEvent::OutputDelta(_)
                    | ModelEvent::ReasoningDelta(_)
                    | ModelEvent::ReasoningSummaryDelta(_)
                    | ModelEvent::WebSearch(_)
                    | ModelEvent::ToolCallDelta { .. }
                    | ModelEvent::ProviderContext { .. }
                    | ModelEvent::GenerationOutputTokens(_)
                    | ModelEvent::HostedToolActivity { .. }
                    | ModelEvent::ToolCallAccepted { .. }
                    | ModelEvent::ServiceTierFallback { .. },
                ) => {}
                ProviderStreamEvent::Request(ProviderRequestEvent::RequestAttemptFailed {
                    kind,
                    usage: attempt_usage,
                }) => {
                    failed_attempts.push((kind, usage.saturating_add(&attempt_usage)));
                    usage = ModelUsage::default();
                    refused = false;
                }
            }
        }
        (usage, failed_attempts, refused)
    };
    let (mut result, (usage, failed_attempts, refused)) =
        tokio::join!(provider_call, collect_usage);
    if refused && !cancellation.is_cancelled() {
        result = Err(content_filtered());
    }
    let outcome = match &result {
        Ok(_) => ProviderRequestOutcome::Completed,
        Err(_) if cancellation.is_cancelled() => ProviderRequestOutcome::Cancelled,
        Err(error) => ProviderRequestOutcome::Failed(error.kind()),
    };
    *next_attempt_index = (*next_attempt_index).max(1);
    for (kind, usage) in failed_attempts {
        *reported = reported.saturating_add(&usage);
        recording
            .record(ProviderRequestUsageEvent::observed(
                context.clone().with_attempt_index(*next_attempt_index),
                usage,
                ProviderRequestOutcome::Failed(kind),
            ))
            .await;
        *next_attempt_index += 1;
    }
    recording
        .record(ProviderRequestUsageEvent::observed(
            context.with_attempt_index(*next_attempt_index),
            usage.clone(),
            outcome,
        ))
        .await;
    *reported = reported.saturating_add(&usage);
    *next_attempt_index += 1;
    result.map(|response| (response, usage))
}

#[cfg(test)]
#[path = "model_request_tests.rs"]
mod tests;
