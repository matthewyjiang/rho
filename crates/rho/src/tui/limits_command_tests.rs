use pretty_assertions::assert_eq;
use rho_protocol::LimitsSample;

use super::*;

// Covers: /limits must open a popup instead of inserting a transcript row or
// queuing a model turn.
// Owner: interactive TUI (unit seam; PTY covers the visible overlay)
#[test]
fn opening_limits_does_not_queue_model_context() {
    let mut app = super::super::tests::test_app();
    app.begin_provider_turn_ui();
    app.start_limits_command();

    assert!(app.pending.steering_prompts().is_empty());
    assert!(app.pending.queued_prompts().is_empty());
    assert!(matches!(
        app.input_ui.composer(),
        super::super::ComposerMode::Panel(super::super::PanelOverlay::Limits(_))
    ));
    assert!(
        app.history
            .entries()
            .iter()
            .all(|entry| !matches!(entry, super::super::Entry::Error(_))),
        "limits overlay must not dump a transcript error, got {:?}",
        app.history.entries()
    );
}

#[tokio::test]
async fn cancelling_limits_query_waits_for_background_task_to_stop() {
    let mut app = super::super::tests::test_app();
    let task_marker = std::sync::Arc::new(());
    let captured_marker = task_marker.clone();
    app.tasks.spawn(
        TaskId::UsageLimits(Some(LimitsSectionId::new("slow".into()))),
        async move {
            let _marker = captured_marker;
            std::future::pending::<()>().await
        },
        |_| UiOutput::UsageLimits(None, Err(UNAVAILABLE)).into(),
    );

    app.cancel_limits_command().await;

    assert!(!app.tasks.has_pending());
    assert_eq!(std::sync::Arc::strong_count(&task_marker), 1);
}

#[test]
fn formats_reset_relative_only_within_one_day() {
    assert_eq!(format_reset_at(200_000, 200_000 - 90 * 60), "in 1h 30m");
    assert!(!format_reset_at(200_000, 0).starts_with("in "));
}

fn section(id: &str, label: &str, remaining: f64) -> LimitsSection {
    let mut section = LimitsSection::new(LimitsSectionId::new(id.into()), "Provider".into());
    let mut window = LimitsWindow::new(label.into());
    window.remaining_percent = Some(remaining);
    section.sample = Some(LimitsSample::new(LimitsOrigin::Cached, 900, vec![window]));
    section.refreshable = true;
    section
}

// Covers: identical display labels and out-of-order replies must not replace
// a sibling's cached reading or stop its spinner. Owner: TUI reconciliation.
#[test]
fn applying_one_provider_leaves_others_checking() {
    let slow = section("a", "Weekly", 40.0);
    let fast = section("b", "Weekly", 80.0);
    let mut view = LimitsView::Rows(vec![
        Row::snapshot(slow.clone()),
        Row::snapshot(fast.clone()),
    ]);
    let mut updated = section("b", "Weekly", 0.0);
    updated.sample.as_mut().unwrap().origin = LimitsOrigin::Live;
    view.finish_refresh(&fast.id, Ok(LimitsReadResponse::new(vec![updated.clone()])));
    let LimitsView::Rows(rows) = &view else {
        panic!()
    };
    assert_eq!(rows[0].section, slow);
    assert!(rows[0].checking);
    assert_eq!(rows[1].section, updated);
    assert!(!rows[1].checking);

    view.finish_refresh(&slow.id, Ok(LimitsReadResponse::new(vec![])));
    assert!(!view.is_checking());
    let LimitsView::Rows(rows) = view else {
        panic!()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].section, updated);
}

#[test]
fn overlay_body_uses_global_window_label_column() {
    let overlay = LimitsView::Rows(vec![
        Row::snapshot(section("a", "5-hour", 40.0)),
        Row::snapshot(section("b", "Monthly", 80.0)),
    ]);
    let lines = overlay_body_lines(&overlay, 80, None, 10);
    let texts: Vec<String> = lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    let five = texts
        .iter()
        .find(|text| text.contains("5-hour"))
        .expect("5-hour row");
    let monthly = texts
        .iter()
        .find(|text| text.contains("Monthly"))
        .expect("Monthly row");
    let five_bar = five
        .find('█')
        .or_else(|| five.find('░'))
        .expect("5-hour bar");
    let monthly_bar = monthly
        .find('█')
        .or_else(|| monthly.find('░'))
        .expect("monthly bar");
    assert_eq!(five_bar, monthly_bar);
}
