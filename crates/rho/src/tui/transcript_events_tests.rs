use std::time::Duration;

use rho_sdk::model::{ContextUsage, ModelUsage};
use rho_sdk::ProviderStreamResetReason;

use crate::tui::{
    activity::ProviderRetryHint,
    app_state::SessionUiPhase,
    cache_stats::CacheRebilled,
    compaction_display::CompactionUiOutcome,
    event_adapter::{compact_finished_event, ViewModelEvent},
    tests::test_app,
    turn_end::TurnReceipt,
    App,
};

fn model_call_metrics() -> rho_sdk::ModelCallMetrics {
    rho_sdk::ModelCallMetrics {
        output_tokens: Some(140),
        time_to_first_token: Some(Duration::from_millis(100)),
        generation_time: Some(Duration::from_millis(1_900)),
        total_latency: Duration::from_secs(2),
        generation_output_tokens: Some(rho_sdk::model::GenerationOutputTokens::Reported(100)),
    }
}

#[test]
fn context_usage_event_is_tracked_separately_from_cumulative_usage() {
    let mut app = test_app();
    app.usage.cumulative_usage = Some(ModelUsage {
        input_tokens: Some(1_000),
        output_tokens: Some(500),
        ..ModelUsage::default()
    });

    assert!(app
        .record_agent_event(ViewModelEvent::ContextUsage(ContextUsage::estimated(
            250,
            Some(10_000),
        )))
        .is_none());

    assert_eq!(
        app.usage.current_context,
        Some(ContextUsage::estimated(250, Some(10_000)))
    );
    assert_eq!(
        app.usage
            .cumulative_usage
            .as_ref()
            .and_then(|usage| usage.input_tokens),
        Some(1_000)
    );
}

#[test]
fn provider_stream_reset_preserves_completed_model_performance() {
    let mut app = test_app();
    let profile = app.info.runtime.model_call_profile();
    app.record_agent_event(ViewModelEvent::ModelCallCompleted {
        profile: profile.clone(),
        metrics: model_call_metrics(),
    });

    app.record_agent_event(ViewModelEvent::ProviderStreamReset(ProviderRetryHint {
        reason: ProviderStreamResetReason::InvalidResponse,
        wait: None,
    }));

    let summary = app.usage.model_performance.summary(&profile);
    assert_eq!(
        summary.average_generation_tokens_per_second,
        Some(100.0 / 1.9)
    );
    assert_eq!(summary.eligible_calls, 1);
}

#[test]
fn step_started_clears_stream_state_without_clearing_model_performance() {
    let mut app = test_app();
    let profile = app.info.runtime.model_call_profile();
    app.streams.assistant_stream.push_delta("current");
    app.streams.reasoning_stream.push_delta("reasoning");
    app.record_agent_event(ViewModelEvent::ModelCallCompleted {
        profile: profile.clone(),
        metrics: model_call_metrics(),
    });

    assert!(app
        .record_agent_event(ViewModelEvent::StepStarted(2))
        .is_none());

    assert!(app.streams.assistant_stream.is_empty());
    assert!(app.streams.reasoning_stream.is_empty());
    let summary = app.usage.model_performance.summary(&profile);
    assert_eq!(
        summary.average_generation_tokens_per_second,
        Some(100.0 / 1.9)
    );
    assert_eq!(app.turn.session_ui(), SessionUiPhase::ProviderTurn);
}

fn complete_model_call(app: &mut App) {
    app.record_agent_event(ViewModelEvent::ModelCallCompleted {
        profile: app.info.runtime.model_call_profile(),
        metrics: rho_sdk::ModelCallMetrics {
            generation_output_tokens: Some(rho_sdk::model::GenerationOutputTokens::Reported(1)),
            ..model_call_metrics()
        },
    });
}

fn report_step_usage(app: &mut App, step: usize, usage: ModelUsage) {
    app.record_agent_event(ViewModelEvent::StepStarted(step));
    app.record_agent_event(ViewModelEvent::Usage(usage));
    complete_model_call(app);
}

// Covers: the event path feeds the tracker a per-step delta, not a
// cumulative snapshot, and compaction resets the prefix before the next call.
// Owner: tui transcript events
#[test]
fn cache_stats_count_a_miss_from_usage_then_model_call_completed() {
    let mut app = test_app();
    app.record_agent_event(ViewModelEvent::RunStarted);
    // Usage events are cumulative within the run. Step 1 establishes a 50K
    // prefix; step 2's snapshot still includes that write plus a larger
    // cache-read total. The per-step delta is a 20K miss; the raw snapshot
    // would look like a full hit.
    report_step_usage(
        &mut app,
        1,
        ModelUsage {
            cache_read_tokens: Some(40_000),
            cache_write_tokens: Some(10_000),
            ..ModelUsage::default()
        },
    );
    report_step_usage(
        &mut app,
        2,
        ModelUsage {
            input_tokens: Some(20_000),
            cache_read_tokens: Some(60_000),
            cache_write_tokens: Some(10_000),
            ..ModelUsage::default()
        },
    );

    assert_eq!(
        app.usage.cache_stats.rebilled(),
        &CacheRebilled {
            missed_tokens: 20_000,
            miss_count: 1,
            extra_cost_usd_micros: 0,
            unpriced_miss_count: 1,
        }
    );

    app.record_agent_event(compact_finished_event(CompactionUiOutcome::unchanged()));
    report_step_usage(
        &mut app,
        3,
        ModelUsage {
            input_tokens: Some(80_000),
            cache_read_tokens: Some(60_000),
            cache_write_tokens: Some(10_000),
            ..ModelUsage::default()
        },
    );

    assert_eq!(app.usage.cache_stats.rebilled().miss_count, 1);
}

// Covers: a turn cut short stamps its receipt on this turn's assistant row, not
// an earlier reply or a later notice.
// Owner: pure unit (turn receipt attachment)
#[test]
fn attach_turn_receipt_stamps_current_turn_assistant() {
    let mut app = test_app();
    app.push_transcript_entry(crate::tui::Entry::Assistant("previous".into()));
    app.push_transcript_entry(crate::tui::Entry::User("prompt".into()));
    app.turn.set_current_turn_start(Some(app.history.len()));
    app.push_transcript_entry(crate::tui::Entry::Assistant("answer".into()));
    app.push_transcript_entry(crate::tui::Entry::Notice("after".into()));

    app.attach_turn_receipt(TurnReceipt::token_limit(Duration::from_secs(15)));

    assert!(matches!(
        app.history.entries(),
        [
            crate::tui::Entry::Assistant(previous),
            crate::tui::Entry::User(_),
            crate::tui::Entry::Assistant(answer),
            crate::tui::Entry::Notice(_)
        ] if previous.receipt.is_none()
            && answer.text == "answer"
            && answer.receipt == Some(TurnReceipt::token_limit(Duration::from_secs(15)))
    ));
}

// Covers: a turn cut short without a reply row still gets its receipt.
// Owner: pure unit (turn receipt attachment)
#[test]
fn attach_turn_receipt_inserts_summary_when_turn_has_no_assistant() {
    let mut app = test_app();
    app.push_transcript_entry(crate::tui::Entry::User("prompt".into()));
    app.turn.set_current_turn_start(Some(app.history.len()));

    app.attach_turn_receipt(TurnReceipt::token_limit(Duration::from_millis(1_500)));

    assert!(matches!(
        app.history.entries(),
        [crate::tui::Entry::User(_), crate::tui::Entry::Assistant(assistant)]
            if assistant.text.is_empty()
                && assistant.receipt == Some(TurnReceipt::token_limit(Duration::from_millis(1_500)))
    ));
}

// Covers: a missing turn start never stamps earlier history.
// Owner: pure unit (turn receipt attachment)
#[test]
fn attach_turn_receipt_without_turn_start_inserts_summary() {
    let mut app = test_app();
    app.push_transcript_entry(crate::tui::Entry::Assistant("previous".into()));

    app.attach_turn_receipt(TurnReceipt::token_limit(Duration::from_secs(4)));

    assert!(matches!(
        app.history.entries(),
        [
            crate::tui::Entry::Assistant(previous),
            crate::tui::Entry::Assistant(summary)
        ] if previous.text == "previous"
            && previous.receipt.is_none()
            && summary.text.is_empty()
            && summary.receipt == Some(TurnReceipt::token_limit(Duration::from_secs(4)))
    ));
}
