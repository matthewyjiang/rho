use std::future::Future;

use crate::{
    model::{Message, ModelResponse, ModelUsage},
    ProviderError, ProviderErrorKind, Retryability, RunEvent,
};

use super::{
    accept_non_tool_command, emit, forward_job_notice, provider_turn, retry_delay::retry_delay,
    stream_capture::StreamCapture, Rho, RunControl, INVALID_RESPONSE_ATTEMPTS,
};

pub(super) struct RequestFailure {
    pub error: ProviderError,
    pub capture: StreamCapture,
}

impl RequestFailure {
    pub(super) fn boxed(error: ProviderError, capture: StreamCapture) -> Box<Self> {
        Box::new(Self { error, capture })
    }
}

#[derive(Clone, Copy)]
pub(super) struct ProviderRequestScope<'a> {
    pub runtime: &'a Rho,
    pub session_id: &'a crate::SessionId,
    pub run_id: &'a crate::RunId,
    pub step_index: usize,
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
    let max_retries = scope.runtime.provider_max_retries;
    let mut retries = 0u32;
    let mut invalid_responses = 0;
    let mut failed_requests = 0u32;
    loop {
        // Held for the attempt, its stream drained, and given back before
        // any wait to retry.
        let permit = admit_request(scope.runtime, scope.session_id, control).await?;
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
        let (response, capture) = match result {
            Ok((response, mut capture)) => {
                next_attempt_index =
                    record_failed_provider_attempts(&scope, next_attempt_index, &mut capture).await;
                let outcome = if response.protocol_issue().is_none() {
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
                failed_requests = failed_requests.saturating_add(1);
                if control.cancellation.is_cancelled()
                    || !failure.error.is_retryable()
                    || retries >= max_retries
                {
                    return Err(failure);
                }
                retries += 1;
                let detail = format!(
                    "provider retry {retries} of {max_retries}: {}",
                    failure.error.message()
                );
                let retry_after = failure.error.retry_after();
                let wait = retry_delay(failed_requests, retry_after);
                let _ = emit(
                    control.events,
                    control.cancellation,
                    RunEvent::ProviderRetryScheduled {
                        retry: retries,
                        max_retries,
                        wait,
                    },
                )
                .await;
                let _ = emit(
                    control.events,
                    control.cancellation,
                    RunEvent::ProviderStreamReset {
                        reason: crate::ProviderStreamResetReason::RetryableFailure {
                            kind: failure.error.kind(),
                            retry_after: retry_after.filter(|delay| !delay.is_zero()),
                        },
                        detail,
                    },
                )
                .await;
                // ProviderStreamReset already abandoned this attempt, so a
                // cancel here must not commit its partials as
                // AbortedAssistant: `serving_run` fails with none.
                serving_run(control, tokio::time::sleep(wait)).await?;
                continue;
            }
        };
        let Some(issue) = response.protocol_issue() else {
            return Ok((response, capture));
        };
        invalid_responses += 1;
        if invalid_responses >= INVALID_RESPONSE_ATTEMPTS || retries >= max_retries {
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
        retries += 1;
        let detail =
            format!("provider retry {retries} of {max_retries}: malformed provider response");
        let _ = emit(
            control.events,
            control.cancellation,
            RunEvent::ProviderStreamReset {
                reason: crate::ProviderStreamResetReason::InvalidResponse,
                detail,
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

/// Waits for the runtime's [`crate::ModelRequestGate`] to admit the next
/// provider request of `session_id`. The run is served meanwhile: a job may
/// be what frees the capacity the gate waits for.
async fn admit_request(
    runtime: &Rho,
    session_id: &crate::SessionId,
    control: &mut RunControl<'_>,
) -> Result<crate::ModelRequestPermit, Box<RequestFailure>> {
    let Some(gate) = runtime.model_request_gate.as_ref() else {
        return Ok(crate::ModelRequestPermit::free());
    };
    serving_run(control, gate.admit(session_id)).await
}

/// Awaits `work`, taking the run's commands and serving its background jobs
/// meanwhile, as a request in flight does. A cancel ends the wait at once,
/// with no partial output to commit.
async fn serving_run<T>(
    control: &mut RunControl<'_>,
    work: impl Future<Output = T>,
) -> Result<T, Box<RequestFailure>> {
    tokio::pin!(work);
    let mut commands_open = true;
    loop {
        tokio::select! {
            // A cancel wins over work ready in the same poll, so no
            // request starts after it.
            biased;
            () = control.cancellation.cancelled() => {
                return Err(RequestFailure::boxed(
                    ProviderError::interrupted("provider request cancelled"),
                    StreamCapture::default(),
                ));
            }
            output = &mut work => return Ok(output),
            command = control.commands.recv(), if commands_open => match command {
                Some(command) => accept_non_tool_command(command, control.steering),
                None => commands_open = false,
            },
            notice = control.async_jobs.poll_event() => {
                if let Err(error) = forward_job_notice(
                    notice,
                    control.pending_outputs,
                    control.hooks,
                    control.events,
                    control.cancellation,
                ).await {
                    return Err(RequestFailure::boxed(
                        ProviderError::interrupted(error.to_string()),
                        StreamCapture::default(),
                    ));
                }
            }
        }
    }
}
