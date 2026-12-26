use super::*;
use rho_sdk::model::ContextUsage;

// Covers: quiet hosts must not reprice estimated context on submit; live
// cost grows from streamed output alone, on top of the daemon's figure.
// Owner: tui transcript usage accounting
#[test]
fn live_stream_estimate_adds_streamed_output_to_the_reported_cost() {
    let mut app = test_app();
    let mut metadata = ModelMetadata::default();
    metadata.cost_default = Some(rho_providers::model::models_dev::ModelCost {
        input_micros_per_m: Some(1_000_000),
        output_micros_per_m: Some(2_000_000),
        ..Default::default()
    });
    app.model_metadata = Some(metadata);
    app.usage.daemon_spend = Some(Some(100));
    app.sync_daemon_main_cost();
    let cost = |app: &App| {
        crate::tui::usage_cost::main_cost_with_live(
            app.usage.main_cost_usd_micros,
            &app.usage.live_stream,
            app.model_metadata.as_ref(),
        )
    };

    app.record_agent_event(ViewModelEvent::RunStarted);
    app.record_agent_event(ViewModelEvent::StepStarted(1));
    app.record_agent_event(ViewModelEvent::ContextUsage(ContextUsage::estimated(
        1_000,
        Some(10_000),
    )));
    let submitted = cost(&app);
    app.record_agent_event(ViewModelEvent::LiveOutputText(
        "a".repeat(16), // 16 chars => 4 tokens
    ));

    assert_eq!((submitted, cost(&app)), (Some(100), Some(108)));
}

// Covers: ending a busy turn must drop live estimates so statusline cost is ledger + subagents
// Owner: tui run lifecycle usage accounting
#[test]
fn end_busy_ui_clears_live_stream_estimate() {
    let mut app = test_app();
    app.record_agent_event(ViewModelEvent::RunStarted);
    app.record_agent_event(ViewModelEvent::StepStarted(1));
    app.record_agent_event(ViewModelEvent::ContextUsage(ContextUsage::estimated(
        2_500,
        Some(10_000),
    )));
    app.record_agent_event(ViewModelEvent::LiveOutputText("abcd".into()));
    assert!(app.usage.live_stream.is_active());

    app.end_busy_ui();

    assert!(!app.usage.live_stream.is_active());
}
