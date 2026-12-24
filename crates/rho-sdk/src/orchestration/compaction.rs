use std::sync::Arc;

use crate::{
    model::{Message, ToolSpec},
    session::{HistoryMetrics, SessionCore},
    CompactionDecision, CompactionSkipReason, CompactionTrigger, ContextEstimate, Error,
    ProviderError, ProviderErrorKind, RunEvent,
};

use super::{
    accepting_commands,
    compaction_limit::CompactionLimit,
    emit,
    provider_request::ProviderRequestScope,
    provider_retries::ProviderRetries,
    run_wait::{admit_request, serving_run},
    RunControl,
};

/// Runs automatic compaction when the policy asks for it, rewriting only the
/// history `limit` allows.
pub(super) async fn maybe_compact(
    core: &Arc<SessionCore>,
    scope: ProviderRequestScope<'_>,
    tool_specs: &[ToolSpec],
    history: &mut Vec<Message>,
    limit: CompactionLimit,
    control: &mut RunControl<'_>,
) -> Result<Option<ContextEstimate>, Error> {
    let estimate = core.advance_context(history, tool_specs);
    let decision = CompactionDecision::evaluate(
        scope.runtime.compaction_policy.as_ref(),
        history.len(),
        estimate,
    )
    .with_extent(limit.extent());
    let Some(compact_end) = limit.compact_end(history.len()) else {
        let decision = decision.blocked_by_pending_tools();
        core.record_compaction_decision(decision);
        if decision.skip_reason() == Some(CompactionSkipReason::PendingAsyncTools) {
            tracing::warn!(
                "skipping compaction: nothing new to compact before pending async tool jobs"
            );
        }
        return Ok(Some(estimate));
    };
    core.record_compaction_decision(decision);
    if decision.skip_reason().is_some() {
        return Ok(Some(estimate));
    }
    // Evaluate the full history above, but give the compactor only the older
    // prefix and that prefix's accounting so a protected suffix cannot distort
    // tail sizing.
    let prefix_estimate = if compact_end == history.len() {
        estimate
    } else {
        core.estimate_context(&history[..compact_end], tool_specs)
    };
    run_compaction(
        core,
        scope,
        tool_specs,
        history,
        compact_end,
        prefix_estimate,
        CompactionTrigger::Automatic,
        control,
    )
    .await?;
    Ok(None)
}

/// Result of compacting after a context-overflow rejection.
pub(super) enum OverflowRecovery {
    /// History shrank; retry the request.
    Retry,
    /// Recovery is not configured or could not shrink history.
    GiveUp,
}

/// Compacts after the provider rejected the current request as too large.
///
/// Only [`ProviderErrorKind::ContextOverflow`] failures are recovered, and only
/// when the host configured an automatic compaction policy: hosts with manual
/// compaction alone keep their history and receive the original error, as do
/// steps whose `limit` is blocked. History after `limit` is never summarized. Emits
/// `ProviderStreamReset` first so hosts discard any partial attempt output.
pub(super) async fn recover_context_overflow(
    core: &Arc<SessionCore>,
    scope: ProviderRequestScope<'_>,
    tool_specs: &[ToolSpec],
    history: &mut Vec<Message>,
    limit: CompactionLimit,
    error: &ProviderError,
    control: &mut RunControl<'_>,
) -> Result<OverflowRecovery, Error> {
    let Some(compact_end) = limit.compact_end(history.len()) else {
        return Ok(OverflowRecovery::GiveUp);
    };
    if error.kind() != ProviderErrorKind::ContextOverflow
        || scope.runtime.compaction_policy.is_none()
        || control.cancellation.is_cancelled()
    {
        return Ok(OverflowRecovery::GiveUp);
    }
    emit_accepting_commands(
        control,
        RunEvent::ProviderStreamReset {
            reason: crate::ProviderStreamResetReason::ContextOverflow,
            detail: "compacting context after the provider rejected an oversized request".into(),
        },
    )
    .await?;
    let estimate = core.estimate_context(&history[..compact_end], tool_specs);
    let outcome = run_compaction(
        core,
        scope,
        tool_specs,
        history,
        compact_end,
        estimate,
        CompactionTrigger::ContextOverflow,
        control,
    )
    .await?;
    if outcome.current_tokens() < outcome.previous_tokens() {
        Ok(OverflowRecovery::Retry)
    } else {
        Ok(OverflowRecovery::GiveUp)
    }
}

/// Runs the configured compactor over `history[..compact_end]`, commits the
/// replacement plus the protected suffix, and reports both compaction events.
///
/// `tool_specs` are the specs this run's provider turns advertise. The request
/// carries them with the session prompt cache key, so a compactor can reuse the
/// provider's cached prefix.
///
/// Results of jobs that finish meanwhile are parked in
/// `control.pending_outputs`.
#[allow(clippy::too_many_arguments)]
async fn run_compaction(
    core: &Arc<SessionCore>,
    scope: ProviderRequestScope<'_>,
    tool_specs: &[ToolSpec],
    history: &mut Vec<Message>,
    compact_end: usize,
    estimate: ContextEstimate,
    trigger: CompactionTrigger,
    control: &mut RunControl<'_>,
) -> Result<crate::CompactionOutcome, Error> {
    emit_accepting_commands(
        control,
        RunEvent::CompactionStarted {
            trigger,
            message_count: history.len(),
        },
    )
    .await?;
    let cancellation = control.cancellation;
    let previous = HistoryMetrics::from_history(history);
    let request = || {
        crate::CompactionRequest::new(history[..compact_end].to_vec(), cancellation.clone())
            .with_context_estimate(estimate)
            .with_trigger(trigger)
            .with_request_context(
                scope.session_id.clone(),
                scope.runtime.usage_parent_session_id.clone(),
                scope.run_id.clone(),
                Some(scope.step_index),
                scope
                    .runtime
                    .workspace
                    .as_ref()
                    .map(|workspace| workspace.root().to_path_buf()),
            )
            .with_session_turn(
                scope.runtime.service_tier,
                tool_specs.to_vec(),
                core.prompt_cache_key(),
            )
    };
    let output = compact_with_retries(scope, request, control).await?;
    let (mut replacement, usage, metadata) = output.into_parts();
    // Do not lose accepted input if the compactor fails or gets cancelled.
    replacement.extend_from_slice(&history[compact_end..]);
    let outcome = core
        .commit_compaction(previous, replacement.clone(), usage, metadata)?
        .with_committed_snapshot(core.persistence_snapshot());
    *history = replacement;
    // Once committed, deliver the checkpoint even if cancellation races with backpressure.
    let completed = control.events.send(RunEvent::CompactionCompleted {
        trigger,
        outcome: outcome.clone(),
    });
    accepting_commands(control.commands, control.steering, completed)
        .await
        .map_err(|_| Error::Interrupted {
            message: "run event consumer was dropped".into(),
            source: None,
        })?;
    Ok(outcome)
}

/// Asks the configured compactor for a replacement, again while it fails with
/// a retryable provider error, as a model request is, on a retry budget of its
/// own.
///
/// No `ProviderStreamReset` goes with those retries: a compaction streams
/// nothing, and a reset would have hosts discard the finished step before it.
async fn compact_with_retries(
    scope: ProviderRequestScope<'_>,
    request: impl Fn() -> crate::CompactionRequest,
    control: &mut RunControl<'_>,
) -> Result<crate::CompactionOutput, Error> {
    let compactor = scope
        .runtime
        .compactor
        .as_ref()
        .expect("builder requires a compactor for automatic policy");
    let cancellation = control.cancellation;
    let mut retries = ProviderRetries::new(scope.runtime.provider_max_retries);
    loop {
        // A compaction may call the model, so it waits on the gate as a
        // request does. The permit is held until the compactor is done and
        // given back before any wait to retry.
        let permit = admit_request(scope.runtime, scope.session_id, control).await?;
        let compaction = async {
            match compactor.cancellation_mode() {
                crate::CompactorCancellationMode::Cooperative => compactor.compact(request()).await,
                crate::CompactorCancellationMode::External => {
                    tokio::select! {
                        result = compactor.compact(request()) => result,
                        () = cancellation.cancelled() => Err(Error::Cancelled),
                    }
                }
            }
        };
        let result = accepting_commands(control.commands, control.steering, compaction).await;
        drop(permit);
        let error = match result {
            Ok(output) => return Ok(output),
            Err(error) => error,
        };
        let wait = match &error {
            Error::Provider(error) if !cancellation.is_cancelled() => retries.take_after(error),
            _ => None,
        };
        let Some(wait) = wait else {
            return Err(error);
        };
        emit_accepting_commands(control, retries.scheduled(wait)).await?;
        serving_run(control, tokio::time::sleep(wait)).await?;
    }
}

/// [`emit`], still answering the run's commands while the event waits for
/// room in the host's channel.
async fn emit_accepting_commands(
    control: &mut RunControl<'_>,
    event: RunEvent,
) -> Result<(), Error> {
    let sent = emit(control.events, control.cancellation, event);
    accepting_commands(control.commands, control.steering, sent).await
}

#[cfg(test)]
#[path = "overflow_recovery_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "compaction_retry_tests.rs"]
mod retry_tests;
