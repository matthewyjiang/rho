use crate::{
    model::{ContentBlock, Message, ModelResponse, ModelStopReason, ModelUsage},
    ProviderError, ProviderErrorKind, Retryability, RunEvent,
};

use super::{
    emit,
    provider_retries::ProviderRetries,
    provider_turn,
    run_wait::{admit_request, serving_run},
    stream_capture::StreamCapture,
    Rho, RunControl, INVALID_RESPONSE_ATTEMPTS,
};

pub(super) struct RequestFailure {
    pub error: ProviderError,
    pub capture: StreamCapture,
}

impl RequestFailure {
    pub(super) fn boxed(error: ProviderError, capture: StreamCapture) -> Box<Self> {
        Box::new(Self { error, capture })
    }

    /// The run stopped between attempts, so there is no partial output to
    /// commit.
    fn between_attempts(error: crate::Error) -> Box<Self> {
        Self::boxed(
            ProviderError::interrupted(error.to_string()),
            StreamCapture::default(),
        )
    }
}

type TurnResult = Result<(ModelResponse, StreamCapture), Box<RequestFailure>>;

/// Makes a turn the provider refused or filtered final: it keeps its text but
/// no tool call, and without text it fails for good, however it ended.
fn end_if_refused(result: TurnResult) -> TurnResult {
    let refused = |capture: &StreamCapture| capture.stop_reason() == Some(ModelStopReason::Refusal);
    match result {
        Ok((ModelResponse::Assistant(mut content), mut capture)) if refused(&capture) => {
            let blocks = content.len();
            content.retain(|block| !matches!(block, ContentBlock::ToolCall(_)));
            let dropped_calls = content.len() < blocks;
            let response = ModelResponse::Assistant(content);
            if response.protocol_issue().is_some() {
                return Err(RequestFailure::boxed(
                    ProviderError::content_filtered(/*diagnostic*/ None),
                    capture,
                ));
            }
            if dropped_calls {
                // Its positions may name a dropped call, which a replay rejects.
                capture.take_assistant_context();
            }
            Ok((response, capture))
        }
        Err(mut failure) if refused(&failure.capture) => {
            failure.error = ProviderError::content_filtered(failure.error.diagnostic());
            Err(failure)
        }
        result => result,
    }
}

/// Makes an empty answer the model's end of the turn. One the provider cut
/// short stays a failure.
fn end_if_empty(result: TurnResult) -> TurnResult {
    match result {
        Err(failure)
            if failure.error.is_empty_response() && failure.capture.stop_reason().is_none() =>
        {
            Ok((ModelResponse::Assistant(Vec::new()), failure.capture))
        }
        result => result,
    }
}

/// Sends the text of a reply the provider returned whole, which no delta
/// announced, so hosts hear it before the step's calls.
async fn announce_text(
    ModelResponse::Assistant(content): &ModelResponse,
    control: &RunControl<'_>,
) {
    for block in content {
        if let ContentBlock::Text(text) = block {
            // A cancelled run ends at its next wait, with this reply whole.
            let _ = emit(
                control.events,
                control.cancellation,
                RunEvent::AssistantTextDelta { text: text.clone() },
            )
            .await;
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ProviderRequestScope<'a> {
    pub runtime: &'a Rho,
    pub session_id: &'a crate::SessionId,
    pub run_id: &'a crate::RunId,
    pub step_index: usize,
    /// Whether an empty answer ends the run. It is then returned as one
    /// without content.
    pub may_end_empty: bool,
}

pub(super) async fn request_valid_response(
    scope: ProviderRequestScope<'_>,
    history: &[Message],
    tools: &[crate::model::ToolSpec],
    accumulated_usage: &ModelUsage,
    reasoning_level: crate::ReasoningLevel,
    prompt_cache_key: Option<&str>,
    control: &mut RunControl<'_>,
) -> Result<(ModelResponse, StreamCapture), Box<RequestFailure>> {
    let mut next_attempt_index = 1;
    // Malformed responses and retryable failures share one retry budget.
    let mut retries = ProviderRetries::new(scope.runtime.provider_max_retries);
    let mut invalid_responses = 0;
    loop {
        // Held for the attempt, its stream drained, and given back before
        // any wait to retry.
        let permit = admit_request(scope.runtime, scope.session_id, control)
            .await
            .map_err(RequestFailure::between_attempts)?;
        let result = provider_turn(
            scope.runtime,
            history,
            tools,
            accumulated_usage,
            reasoning_level,
            prompt_cache_key,
            control,
        )
        .await;
        drop(permit);
        let mut result = end_if_refused(result);
        if scope.may_end_empty {
            result = end_if_empty(result);
        }
        let issue_in = |response: &ModelResponse, capture: &StreamCapture| {
            let ModelResponse::Assistant(content) = response;
            let ends = scope.may_end_empty && content.is_empty() && capture.stop_reason().is_none();
            response.protocol_issue().filter(|_| !ends)
        };
        let (response, capture) = match result {
            Ok((response, mut capture)) => {
                next_attempt_index =
                    record_failed_provider_attempts(&scope, next_attempt_index, &mut capture).await;
                let outcome = if issue_in(&response, &capture).is_none() {
                    crate::ProviderRequestOutcome::Completed
                } else {
                    crate::ProviderRequestOutcome::InvalidResponse
                };
                record_request_usage(&scope, next_attempt_index, capture.usage().clone(), outcome)
                    .await;
                next_attempt_index += 1;
                (response, capture)
            }
            Err(mut failure) => {
                next_attempt_index = record_failed_provider_attempts(
                    &scope,
                    next_attempt_index,
                    &mut failure.capture,
                )
                .await;
                let outcome = if control.cancellation.is_cancelled() {
                    crate::ProviderRequestOutcome::Cancelled
                } else {
                    crate::ProviderRequestOutcome::Failed(failure.error.kind())
                };
                record_request_usage(
                    &scope,
                    next_attempt_index,
                    failure.capture.usage().clone(),
                    outcome,
                )
                .await;
                next_attempt_index += 1;
                if control.cancellation.is_cancelled() {
                    return Err(failure);
                }
                let Some(wait) = retries.take_after(&failure.error) else {
                    return Err(failure);
                };
                let _ = emit(
                    control.events,
                    control.cancellation,
                    retries.scheduled(wait),
                )
                .await;
                let _ = emit(
                    control.events,
                    control.cancellation,
                    RunEvent::ProviderStreamReset {
                        reason: crate::ProviderStreamResetReason::RetryableFailure {
                            kind: failure.error.kind(),
                            retry_after: failure
                                .error
                                .retry_after()
                                .filter(|delay| !delay.is_zero()),
                        },
                        detail: retries.describe(failure.error.message()),
                    },
                )
                .await;
                // ProviderStreamReset already abandoned this attempt, so a
                // cancel here must not commit its partials as
                // AbortedAssistant.
                serving_run(control, tokio::time::sleep(wait))
                    .await
                    .map_err(RequestFailure::between_attempts)?;
                continue;
            }
        };
        let Some(issue) = issue_in(&response, &capture) else {
            if !capture.streamed_text() {
                announce_text(&response, control).await;
            }
            return Ok((response, capture));
        };
        invalid_responses += 1;
        if invalid_responses >= INVALID_RESPONSE_ATTEMPTS || !retries.take() {
            // Invalid attempts are discarded; do not install stream fragments
            // into session history on the terminal failure path.
            return Err(RequestFailure::boxed(
                ProviderError::new(
                    ProviderErrorKind::InvalidResponse,
                    issue,
                    Retryability::Permanent,
                ),
                StreamCapture::default(),
            ));
        }
        let _ = emit(
            control.events,
            control.cancellation,
            RunEvent::ProviderStreamReset {
                reason: crate::ProviderStreamResetReason::InvalidResponse,
                detail: retries.describe("malformed provider response"),
            },
        )
        .await;
    }
}

async fn record_failed_provider_attempts(
    scope: &ProviderRequestScope<'_>,
    mut next_attempt_index: usize,
    capture: &mut StreamCapture,
) -> usize {
    for (kind, usage) in capture.take_failed_attempts() {
        record_request_usage(
            scope,
            next_attempt_index,
            usage,
            crate::ProviderRequestOutcome::Failed(kind),
        )
        .await;
        next_attempt_index += 1;
    }
    next_attempt_index
}

async fn record_request_usage(
    scope: &ProviderRequestScope<'_>,
    attempt_index: usize,
    usage: ModelUsage,
    outcome: crate::ProviderRequestOutcome,
) {
    let mut context = crate::ProviderRequestUsageContext::new(
        scope.runtime.provider.identity(),
        scope.session_id.clone(),
        scope.run_id.clone(),
        scope.step_index,
        attempt_index,
        scope
            .runtime
            .workspace
            .as_ref()
            .map(|workspace| workspace.root().to_path_buf()),
        scope.runtime.usage_purpose.clone(),
    );
    if let Some(parent_session_id) = &scope.runtime.usage_parent_session_id {
        context = context.with_parent_session_id(parent_session_id.clone());
    }
    scope
        .runtime
        .usage_recording
        .record(crate::ProviderRequestUsageEvent::observed(
            context, usage, outcome,
        ))
        .await;
}
