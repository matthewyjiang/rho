use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use pretty_assertions::assert_eq;
use ratatui::layout::Rect;
use tempfile::TempDir;

use super::*;
use rho_sdk::model::ModelUsage;

fn resolved_identity_line(
    status: Option<&RunStatus>,
    usage: Option<&ModelUsage>,
    now: u64,
) -> String {
    identity_line(status, status.and_then(attach_reasoning), usage, now)
}

/// The display settings of a parent TUI on the default settings.
fn default_display() -> AttachmentDisplaySettings {
    let settings = crate::tui::TuiSettings::default();
    AttachmentDisplaySettings {
        show_reasoning_output: settings.show_reasoning_output,
        zen_mode: settings.zen_mode,
        max_tool_output_lines: settings.max_tool_output_lines,
    }
}

fn test_app() -> (TempDir, AttachmentApp) {
    let directory = TempDir::new().unwrap();
    let app = AttachmentApp::new("abc123", directory.path().to_path_buf(), default_display());
    (directory, app)
}

/// The view's first three header rows as drawn at 100 columns.
fn header_rows(app: &mut AttachmentApp) -> Vec<String> {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
    terminal
        .draw(|frame| app.draw(frame, /*parent_notice*/ None))
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..3)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn line_text(lines: &[Line<'static>]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect()
}

#[test]
fn parallel_pending_tools_keep_independent_slots() {
    let (_directory, mut app) = test_app();
    let card_a = rho_protocol::display::ToolCard::new(
        rho_protocol::display::ToolCardStatus::Running,
        rho_protocol::display::ToolFamily::FileCommand,
        rho_protocol::display::ToolHeader::call("read_file", Some("a.rs".into())),
    );
    let card_b = rho_protocol::display::ToolCard::new(
        rho_protocol::display::ToolCardStatus::Running,
        rho_protocol::display::ToolFamily::FileCommand,
        rho_protocol::display::ToolHeader::call("read_file", Some("b.rs".into())),
    );
    app.apply_event(AttachmentEvent::ToolStarted {
        key: Some("call-a".into()),
        card: card_a.clone(),
    });
    app.apply_event(AttachmentEvent::ToolStarted {
        key: Some("call-b".into()),
        card: card_b.clone(),
    });
    app.apply_event(AttachmentEvent::ToolUpdated {
        key: Some("call-a".into()),
        card: card_a
            .clone()
            .with_facts(vec![rho_protocol::display::ToolFact::Meta {
                text: "reading".into(),
            }]),
    });
    assert_eq!(
        app.pending_order,
        vec!["call-a".to_string(), "call-b".to_string()]
    );
    assert_eq!(app.pending_tools.len(), 2);

    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("call-b".into()),
        presentation: card_b
            .clone()
            .with_facts(vec![rho_protocol::display::ToolFact::Count {
                label: "lines".into(),
                value: 2,
                detail: None,
            }])
            .into(),
    });
    assert_eq!(app.pending_order, vec!["call-a".to_string()]);
    assert!(app.pending_tools.contains_key("call-a"));
    assert!(!app.pending_tools.contains_key("call-b"));
    match app.transcript.last() {
        Some(Entry::Tool(ToolEntry {
            presentation: rho_protocol::display::Presentation::Card(card),
            ..
        })) => {
            assert_eq!(card.header_text(), "● read_file(b.rs)");
        }
        other => panic!("unexpected transcript tail: {other:?}"),
    }
}

#[test]
fn provider_retry_replaces_output_but_preserves_presented_events() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::Prompt("delegated task".into()));
    app.apply_event(AttachmentEvent::StepStarted);
    app.apply_event(AttachmentEvent::AssistantTextDelta("discard me".into()));
    app.apply_event(AttachmentEvent::Notice("keep notice".into()));
    app.apply_event(AttachmentEvent::ToolFinished {
        key: None,
        presentation: rho_protocol::display::ToolCard::new(
            rho_protocol::display::ToolCardStatus::Ok,
            rho_protocol::display::ToolFamily::Default,
            rho_protocol::display::ToolHeader::call("keep tool", None),
        )
        .into(),
    });
    app.apply_event(AttachmentEvent::ReasoningDelta("discard reasoning".into()));
    app.apply_event(AttachmentEvent::ProviderStreamReset);
    app.apply_event(AttachmentEvent::AssistantTextDelta("keep me".into()));

    assert!(matches!(
        app.transcript.as_slice(),
        [
            Entry::User(prompt),
            Entry::Notice(notice),
            Entry::Tool(ToolEntry { presentation: rho_protocol::display::Presentation::Card(card), .. }),
            Entry::Assistant(answer)
        ] if prompt == "delegated task"
            && notice == "keep notice"
            && card.header_text() == "✓ keep tool"
            && answer.text == "keep me"
    ));
}

#[test]
fn attached_view_ignores_prompt_input() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::Prompt("delegated task".into()));

    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::Char('x'),
        KeyModifiers::NONE,
    )));
    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));

    assert_eq!(app.transcript.len(), 1);
    assert!(matches!(
        &app.transcript[0],
        Entry::User(prompt) if prompt == "delegated task"
    ));
}

#[test]
fn provider_retry_preserves_failed_attempt_usage() {
    let (_directory, mut app) = test_app();

    app.apply_event(AttachmentEvent::StepStarted);
    app.apply_event(AttachmentEvent::Usage(ModelUsage {
        input_tokens: Some(100),
        output_tokens: Some(10),
        cache_read_tokens: Some(50),
        ..ModelUsage::default()
    }));
    app.apply_event(AttachmentEvent::ProviderStreamReset);
    app.apply_event(AttachmentEvent::Usage(ModelUsage {
        input_tokens: Some(40),
        output_tokens: Some(4),
        cache_read_tokens: Some(20),
        ..ModelUsage::default()
    }));

    assert_eq!(
        app.run_usage.current(),
        Some(&ModelUsage {
            input_tokens: Some(140),
            output_tokens: Some(14),
            cache_read_tokens: Some(70),
            total_tokens: Some(224),
            ..ModelUsage::default()
        })
    );
}

#[test]
fn multi_step_usage_replaces_live_run_snapshot() {
    let (_directory, mut app) = test_app();

    app.apply_event(AttachmentEvent::StepStarted);
    app.apply_event(AttachmentEvent::Usage(ModelUsage {
        input_tokens: Some(100),
        output_tokens: Some(20),
        cache_read_tokens: Some(50),
        ..ModelUsage::default()
    }));
    app.apply_event(AttachmentEvent::StepStarted);
    app.apply_event(AttachmentEvent::Usage(ModelUsage {
        input_tokens: Some(200),
        output_tokens: Some(60),
        cache_read_tokens: Some(150),
        ..ModelUsage::default()
    }));

    assert_eq!(
        app.run_usage.current(),
        Some(&ModelUsage {
            input_tokens: Some(200),
            output_tokens: Some(60),
            cache_read_tokens: Some(150),
            ..ModelUsage::default()
        })
    );
}

// Covers: attach render policy mirrors interactive show_reasoning_output + zen_mode.
// Owner: AttachmentDisplaySettings + paint_history.
#[test]
fn history_lines_follow_display_settings() {
    let directory = TempDir::new().unwrap();
    let mut app = AttachmentApp::new("abc123", directory.path().to_path_buf(), default_display());
    app.apply_event(AttachmentEvent::Prompt("task".into()));
    app.apply_event(AttachmentEvent::ReasoningDelta("secret plan".into()));
    app.apply_event(AttachmentEvent::AssistantTextDelta("answer".into()));
    app.apply_event(AttachmentEvent::ToolFinished {
        key: None,
        presentation: rho_protocol::display::ToolCard::new(
            rho_protocol::display::ToolCardStatus::Ok,
            rho_protocol::display::ToolFamily::Default,
            rho_protocol::display::ToolHeader::call("read_file", Some("a.rs".into())),
        )
        .into(),
    });

    let visible = |app: &AttachmentApp| line_text(&app.paint_history(80).lines);

    let full = visible(&app);
    assert!(full.iter().any(|line| line.contains("secret plan")));
    assert!(full.iter().any(|line| line.contains("answer")));
    assert!(full.iter().any(|line| line.contains("read_file")));

    app.display.show_reasoning_output = false;
    let hidden_reasoning = visible(&app);
    assert!(hidden_reasoning
        .iter()
        .all(|line| !line.contains("secret plan")));
    assert!(hidden_reasoning.iter().any(|line| line.contains("answer")));
    assert!(hidden_reasoning
        .iter()
        .any(|line| line.contains("read_file")));
    // Ingest stays complete so journal bookkeeping is unchanged.
    assert!(matches!(
        app.transcript.as_slice(),
        [
            Entry::User(_),
            Entry::Reasoning(_),
            Entry::Assistant(_),
            Entry::Tool(_)
        ]
    ));

    app.display.zen_mode = true;
    app.display.show_reasoning_output = true;
    let zen = visible(&app);
    assert!(zen.iter().all(|line| !line.contains("secret plan")));
    assert!(zen.iter().all(|line| !line.contains("read_file")));
    assert!(zen.iter().any(|line| line.contains("answer")));
    assert!(zen.iter().any(|line| line.contains("task")));
    // The hidden tool still leaves one summary row where its card was.
    let summary = line_text(&crate::tui::render::entry_lines(
        &zen_tool_run::summary_entry(1),
        80,
        app.display.max_tool_output_lines,
        crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT,
    ));
    assert_eq!(zen[zen.len() - summary.len()..], summary[..]);
}

// Covers: attach zen keeps conversation notifications visible, splitting tool
// runs around them like the interactive transcript.
// Owner: AttachmentDisplaySettings + paint_history.
#[test]
fn zen_keeps_conversation_notifications_between_tool_summaries() {
    let (_directory, mut app) = test_app();
    app.display.zen_mode = true;
    let tool = || AttachmentEvent::ToolFinished {
        key: None,
        presentation: rho_protocol::display::ToolCard::new(
            rho_protocol::display::ToolCardStatus::Ok,
            rho_protocol::display::ToolFamily::Default,
            rho_protocol::display::ToolHeader::call("read_file", Some("a.rs".into())),
        )
        .into(),
    };
    let card = rho_other_agents::presentation::parent_message_card(
        "keep going".into(),
        rho_protocol::display::NotificationDelivery::Received,
        "detail".into(),
    );
    app.apply_event(tool());
    app.apply_event(AttachmentEvent::Message(Box::new(card.clone())));
    app.apply_event(tool());

    let notification = Entry::Tool(ToolEntry::new(
        rho_protocol::display::Presentation::Notification(Box::new(card)),
        /*expanded*/ false,
        /*image*/ None,
        /*started_at*/ None,
    ));
    let expected = [
        zen_tool_run::summary_entry(1),
        notification,
        zen_tool_run::summary_entry(1),
    ]
    .iter()
    .flat_map(|entry| {
        crate::tui::render::entry_lines(
            entry,
            80,
            app.display.max_tool_output_lines,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT,
        )
    })
    .collect::<Vec<_>>();
    assert_eq!(
        line_text(&app.paint_history(80).lines),
        line_text(&expected)
    );
}

// Covers: max_tool_output_lines comes from display settings, not a local constant.
// Owner: AttachmentDisplaySettings + paint_history.
#[test]
fn history_lines_honor_max_tool_output_lines() {
    let directory = TempDir::new().unwrap();
    let mut app = AttachmentApp::new(
        "abc123",
        directory.path().to_path_buf(),
        AttachmentDisplaySettings {
            max_tool_output_lines: 1,
            ..default_display()
        },
    );
    let body = (0..5).map(|i| format!("line-{i}")).collect::<Vec<_>>();
    app.apply_event(AttachmentEvent::ToolFinished {
        key: None,
        presentation: rho_protocol::display::ToolCard::new(
            rho_protocol::display::ToolCardStatus::Ok,
            rho_protocol::display::ToolFamily::Default,
            rho_protocol::display::ToolHeader::call("bash", None),
        )
        .with_body(rho_protocol::display::ToolBody::Lines(body))
        .into(),
    });

    let lines = line_text(&app.paint_history(80).lines);
    assert!(lines.iter().any(|line| line.contains("line-0")));
    assert!(lines.iter().all(|line| !line.contains("line-4")));
}

fn activity_line(app: &AttachmentApp, activity: &str) -> String {
    let rate = app.generation_rate.tokens_per_second();
    activity_metrics_line(
        activity, /*context*/ None, /*run_usage*/ None, /*status*/ None, rate,
    )
}

// Covers: attach header shows the token-weighted tok/s average of journaled
// calls, which a call too small to measure leaves as it was.
// Owner: attach viewer
#[test]
fn eligible_model_calls_show_generation_rate() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::ModelCallCompleted {
        generation_output_tokens: 100,
        generation_time_ms: 2_000,
    });
    assert_eq!(
        activity_line(&app, "assistant text"),
        "assistant text · 50 tok/s"
    );

    for (generation_output_tokens, generation_time_ms) in [(31, 2_000), (100, 499)] {
        app.apply_event(AttachmentEvent::ModelCallCompleted {
            generation_output_tokens,
            generation_time_ms,
        });
    }

    app.apply_event(AttachmentEvent::ModelCallCompleted {
        generation_output_tokens: 300,
        generation_time_ms: 3_000,
    });
    assert_eq!(
        activity_line(&app, "assistant text"),
        "assistant text · 80 tok/s"
    );
}

#[test]
fn identity_line_handles_partial_model_fields() {
    // A Rho status needs both provider and model before it can name one.
    assert_eq!(
        resolved_identity_line(
            Some(&RunStatus {
                model: Some("gpt-5.5".into()),
                turns: 1,
                ..RunStatus::default()
            }),
            None,
            /* now_unix_secs */ 0,
        ),
        "turn 1"
    );
    // An unpinned Claude run still names the runtime honestly.
    assert_eq!(
        resolved_identity_line(
            Some(&RunStatus {
                provider: Some("claude-code".into()),
                runtime: Some(rho_other_agents::agent_runtime::AgentRuntime::ClaudeCli.into()),
                turns: 2,
                ..RunStatus::default()
            }),
            None,
            /* now_unix_secs */ 0,
        ),
        "claude-code (no model pinned; Claude Code chooses) · claude-cli · turn 2"
    );
    assert_eq!(resolved_identity_line(None, None, 0), "");
}

// Covers: attach must not advertise a level the bound model ignores; Claude
// still shows a bound effort because models.dev does not describe that runtime.
// Owner: attach chrome
#[test]
fn identity_line_omits_reasoning_when_the_model_cannot_use_it() {
    use rho_providers::model::{
        display_name::ModelDisplayNameCacheGuard, models_dev::with_models_dev_cache_dir_for_tests,
    };

    let catalog = tempfile::tempdir().unwrap();
    with_models_dev_cache_dir_for_tests(catalog.path().to_path_buf(), || {
        let _names = ModelDisplayNameCacheGuard::new();
        assert_eq!(
            resolved_identity_line(
                Some(&RunStatus {
                    provider: Some("github-copilot".into()),
                    model: Some("gpt-4o".into()),
                    runtime: Some(rho_other_agents::agent_runtime::AgentRuntime::Rho.into()),
                    reasoning: Some(rho_sdk::ReasoningLevel::High),
                    turns: 1,
                    ..RunStatus::default()
                }),
                None,
                /* now_unix_secs */ 0,
            ),
            "github-copilot/gpt-4o · rho · turn 1"
        );
        assert_eq!(
            resolved_identity_line(
                Some(&RunStatus {
                    provider: Some("claude-code".into()),
                    runtime: Some(rho_other_agents::agent_runtime::AgentRuntime::ClaudeCli.into()),
                    reasoning: Some(rho_sdk::ReasoningLevel::High),
                    turns: 2,
                    ..RunStatus::default()
                }),
                None,
                /* now_unix_secs */ 0,
            ),
            "claude-code (no model pinned; Claude Code chooses) · high · claude-cli · turn 2"
        );
    });
}

#[test]
fn format_run_cost_prefers_status_total_via_shared_usd_helper() {
    assert_eq!(
        format_run_cost(
            &RunStatus {
                total_cost_usd: Some(0.0388),
                ..RunStatus::default()
            },
            Some(&ModelUsage {
                cost_usd_micros: Some(99),
                ..ModelUsage::default()
            }),
        )
        .as_deref(),
        Some("$0.039")
    );
    assert_eq!(
        format_run_cost(
            &RunStatus::default(),
            Some(&ModelUsage {
                cost_usd_micros: Some(12_500),
                ..ModelUsage::default()
            }),
        )
        .as_deref(),
        Some("$0.013")
    );
}

fn long_body_card() -> rho_protocol::display::ToolCard {
    rho_protocol::display::ToolCard::new(
        rho_protocol::display::ToolCardStatus::Ok,
        rho_protocol::display::ToolFamily::FileCommand,
        rho_protocol::display::ToolHeader::shell("$", Some("seq 20".into())),
    )
    .with_body(rho_protocol::display::ToolBody::Lines(
        (0..20).map(|i| format!("out-{i}")).collect(),
    ))
}

fn short_body_card() -> rho_protocol::display::ToolCard {
    rho_protocol::display::ToolCard::new(
        rho_protocol::display::ToolCardStatus::Ok,
        rho_protocol::display::ToolFamily::Default,
        rho_protocol::display::ToolHeader::call("echo", None),
    )
    .with_body(rho_protocol::display::ToolBody::Lines(vec!["ok".into()]))
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn click_card(app: &mut AttachmentApp, column: u16, row: u16) {
    app.handle_event(mouse(MouseEventKind::Down(MouseButton::Left), column, row));
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), column, row));
}

fn sync_view(app: &mut AttachmentApp, width: u16, height: u16) {
    let lines = app.paint_history(width as usize).lines;
    app.sync_history_geometry(Rect::new(0, 4, width, height), lines.len(), width as usize);
}

fn transcript_tool(app: &AttachmentApp, index: usize) -> &ToolEntry {
    match app.transcript.get(index) {
        Some(Entry::Tool(tool)) => tool,
        other => panic!("expected tool at {index}, got {other:?}"),
    }
}

// Covers: click expands and collapses an over-budget finished card
// Owner: attach event loop
#[test]
fn click_toggles_finished_over_budget_card() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("call-1".into()),
        presentation: long_body_card().into(),
    });
    sync_view(&mut app, 80, 30);
    let collapsed_len = app.paint_history(80).lines.len();

    click_card(&mut app, 8, 5);
    assert!(transcript_tool(&app, 0).expanded);
    assert!(app.paint_history(80).lines.len() > collapsed_len);

    click_card(&mut app, 8, 5);
    assert!(!transcript_tool(&app, 0).expanded);
    assert_eq!(app.paint_history(80).lines.len(), collapsed_len);
}

// Covers: mouse events reuse the cached history render instead of re-painting
// the whole transcript per event, while content and toggles invalidate it
// Owner: attach paint cache
#[test]
fn mouse_events_reuse_painted_history() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("call-1".into()),
        presentation: long_body_card().into(),
    });
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 30)).expect("test terminal");
    terminal
        .draw(|frame| app.draw(frame, /*parent_notice*/ None))
        .expect("baseline draw");
    let painted_ptr = app
        .painted
        .as_ref()
        .expect("painted after draw")
        .lines
        .as_ptr();

    app.handle_event(mouse(MouseEventKind::Moved, 8, 5));
    app.handle_event(mouse(MouseEventKind::Down(MouseButton::Left), 8, 5));
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), 8, 6));
    terminal
        .draw(|frame| app.draw(frame, /*parent_notice*/ None))
        .expect("hover draw");
    assert_eq!(
        app.painted
            .as_ref()
            .expect("painted after mouse events")
            .lines
            .as_ptr(),
        painted_ptr,
        "mouse events must not rebuild the painted history"
    );

    click_card(&mut app, 8, 5);
    assert!(
        app.painted.is_none(),
        "toggling a card must invalidate the painted history"
    );

    terminal
        .draw(|frame| app.draw(frame, /*parent_notice*/ None))
        .expect("toggle draw");
    let after_toggle_ptr = app
        .painted
        .as_ref()
        .expect("painted after toggle draw")
        .lines
        .as_ptr();
    app.apply_event(AttachmentEvent::Usage(ModelUsage {
        input_tokens: Some(10),
        ..ModelUsage::default()
    }));
    app.apply_event(AttachmentEvent::ContextUsage(ContextUsage::estimated(
        10, None,
    )));
    app.apply_event(AttachmentEvent::StepStarted);
    assert_eq!(
        app.painted
            .as_ref()
            .expect("painted after header-only events")
            .lines
            .as_ptr(),
        after_toggle_ptr,
        "header-only events must not rebuild the painted history"
    );

    app.apply_event(AttachmentEvent::Notice("new content".into()));
    assert!(
        app.painted.is_none(),
        "content changes must invalidate the painted history"
    );
}

// Covers: under-budget cards ignore click
// Owner: attach event loop
#[test]
fn click_ignores_under_budget_card() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("call-1".into()),
        presentation: short_body_card().into(),
    });
    sync_view(&mut app, 80, 20);
    click_card(&mut app, 8, 5);
    assert!(!transcript_tool(&app, 0).expanded);
}

/// Bold flag plus ink color of every text cell in `row`: the look the hover
/// lift changes without changing text.
fn row_look(
    terminal: &ratatui::Terminal<ratatui::backend::TestBackend>,
    row: u16,
) -> Vec<(bool, ratatui::style::Color)> {
    (0..80u16)
        .filter_map(|column| {
            let cell = &terminal.backend().buffer()[(column, row)];
            (!cell.symbol().trim().is_empty()).then_some((
                cell.modifier.contains(ratatui::style::Modifier::BOLD),
                cell.fg,
            ))
        })
        .collect()
}

// Covers: hover lift derives from the pointer at draw time, so it follows the
// pointer off-card and re-anchors after a click toggle reshapes the card
// Owner: attach draw
#[test]
fn draw_hover_lift_follows_pointer_and_survives_toggle() {
    // Pin the global theme: terminal mode without a palette sample lifts named
    // ink to bold, guaranteeing an observable change on the body row.
    Theme::apply_committed("terminal");
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("call-1".into()),
        presentation: long_body_card().into(),
    });
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 30)).expect("test terminal");
    terminal
        .draw(|frame| app.draw(frame, /*parent_notice*/ None))
        .expect("baseline draw");

    let baseline = row_look(&terminal, 5);
    assert!(!baseline.is_empty(), "card body row has text cells");

    // Pointer over the header, outside the history viewport: no lift.
    app.handle_event(mouse(MouseEventKind::Moved, 8, 1));
    terminal
        .draw(|frame| app.draw(frame, /*parent_notice*/ None))
        .expect("header draw");
    assert_eq!(
        row_look(&terminal, 5),
        baseline,
        "pointer off-card must not lift"
    );

    // Pointer over the card: lift.
    app.handle_event(mouse(MouseEventKind::Moved, 8, 5));
    terminal
        .draw(|frame| app.draw(frame, /*parent_notice*/ None))
        .expect("hover draw");
    assert_ne!(
        row_look(&terminal, 5),
        baseline,
        "pointer on-card must lift"
    );

    // Click expands the card; the next draw re-anchors the lift to the
    // reshaped card under the stationary pointer instead of dropping it.
    click_card(&mut app, 8, 5);
    terminal
        .draw(|frame| app.draw(frame, /*parent_notice*/ None))
        .expect("toggle draw");
    assert!(transcript_tool(&app, 0).expanded);
    assert_ne!(
        row_look(&terminal, 5),
        baseline,
        "lift must re-anchor after toggle"
    );
}

// Covers: releasing a scrollbar drag over a card must not toggle
// Owner: attach event loop
#[test]
fn scrollbar_drag_release_does_not_toggle() {
    let (_directory, mut app) = test_app();
    for i in 0..8 {
        app.apply_event(AttachmentEvent::ToolFinished {
            key: Some(format!("call-{i}")),
            presentation: long_body_card().into(),
        });
    }
    sync_view(&mut app, 80, 8);
    // Far longer than the real reveal so a stalled runner cannot hide the
    // scrollbar before the drag reads the live clock.
    app.scroll.reveal(
        std::time::Instant::now(),
        std::time::Duration::from_secs(60),
    );

    app.handle_event(mouse(MouseEventKind::Down(MouseButton::Left), 79, 4));
    assert!(app.scroll.drag().is_some());
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), 8, 5));
    assert!(app
        .transcript
        .iter()
        .filter_map(|entry| match entry {
            Entry::Tool(tool) => Some(tool.expanded),
            _ => None,
        })
        .all(|expanded| !expanded));
}

// Covers: releasing a card-to-card drag must not toggle the release target
// Owner: attach event loop
#[test]
fn card_to_card_drag_release_does_not_toggle() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("call-1".into()),
        presentation: long_body_card().into(),
    });
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("call-2".into()),
        presentation: long_body_card().into(),
    });
    sync_view(&mut app, 80, 40);
    let first_height = match app.transcript.first() {
        Some(entry) => HistoryItem::Transcript { index: 0, entry }
            .paint_lines(80, app.display.max_tool_output_lines())
            .len(),
        None => panic!("expected first transcript tool"),
    };
    let second_row = 4u16.saturating_add(u16::try_from(first_height).expect("card height"));

    app.handle_event(mouse(MouseEventKind::Down(MouseButton::Left), 8, 5));
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), 8, second_row));
    assert!(!transcript_tool(&app, 0).expanded);
    assert!(!transcript_tool(&app, 1).expanded);
}

// Covers: leaving a card then releasing on it again is a drag, not a click
// Owner: attach event loop
#[test]
fn drag_away_and_back_does_not_toggle() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("call-1".into()),
        presentation: long_body_card().into(),
    });
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("call-2".into()),
        presentation: long_body_card().into(),
    });
    sync_view(&mut app, 80, 40);
    let first_height = match app.transcript.first() {
        Some(entry) => HistoryItem::Transcript { index: 0, entry }
            .paint_lines(80, app.display.max_tool_output_lines())
            .len(),
        None => panic!("expected first transcript tool"),
    };
    let second_row = 4u16.saturating_add(u16::try_from(first_height).expect("card height"));

    app.handle_event(mouse(MouseEventKind::Down(MouseButton::Left), 8, 5));
    app.handle_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        8,
        second_row,
    ));
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), 8, 5));
    assert!(!transcript_tool(&app, 0).expanded);
    assert!(!transcript_tool(&app, 1).expanded);
}

// Covers: finishing the pressed pending card still expands when another pending remains
// Owner: attach event loop
#[test]
fn pending_finish_during_click_still_toggles_with_sibling_pending() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::ToolStarted {
        key: Some("first".into()),
        card: long_body_card(),
    });
    app.apply_event(AttachmentEvent::ToolStarted {
        key: Some("second".into()),
        card: long_body_card(),
    });
    sync_view(&mut app, 80, 40);
    let first_height = HistoryItem::Pending {
        key: "first",
        tool: &app.pending_tools["first"],
    }
    .paint_lines(80, app.display.max_tool_output_lines())
    .len();
    let second_row = 4u16.saturating_add(u16::try_from(first_height).expect("card height"));

    app.handle_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        8,
        second_row,
    ));
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("second".into()),
        presentation: long_body_card().into(),
    });
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), 8, second_row));
    assert!(transcript_tool(&app, 0).expanded);
    assert!(!app.pending_tools["first"].expanded);
}

// Covers: provider reset must not drop a click on a tool that just finished
// Owner: attach event loop
#[test]
fn pending_finish_then_reset_still_toggles_pressed_card() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::Prompt("task".into()));
    app.apply_event(AttachmentEvent::StepStarted);
    app.apply_event(AttachmentEvent::AssistantTextDelta("retry this".into()));
    app.apply_event(AttachmentEvent::ToolStarted {
        key: Some("live".into()),
        card: long_body_card(),
    });
    sync_view(&mut app, 80, 40);
    let pending_row = {
        let mut start = 0usize;
        for item in app.history_items(None) {
            let height = item
                .paint_lines(80, app.display.max_tool_output_lines())
                .len();
            if matches!(item, HistoryItem::Pending { key: "live", .. }) {
                break;
            }
            start = start.saturating_add(height);
        }
        4u16.saturating_add(u16::try_from(start).expect("pending row"))
    };

    app.handle_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        8,
        pending_row,
    ));
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("live".into()),
        presentation: long_body_card().into(),
    });
    app.apply_event(AttachmentEvent::ProviderStreamReset);
    app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), 8, pending_row));
    assert!(transcript_tool(&app, 1).expanded);
}

// Covers: focus change or resize must not complete a card press
// Owner: attach event loop
#[test]
fn interrupted_press_does_not_toggle() {
    let interrupts = [Event::FocusLost, Event::FocusGained, Event::Resize(80, 24)];
    for interrupt in interrupts {
        let (_directory, mut app) = test_app();
        app.apply_event(AttachmentEvent::ToolFinished {
            key: Some("call-1".into()),
            presentation: long_body_card().into(),
        });
        sync_view(&mut app, 80, 30);
        app.handle_event(mouse(MouseEventKind::Down(MouseButton::Left), 8, 5));
        let label = format!("{interrupt:?}");
        app.handle_event(interrupt);
        app.handle_event(mouse(MouseEventKind::Up(MouseButton::Left), 8, 5));
        assert!(!transcript_tool(&app, 0).expanded, "{label}");
    }
}

// Covers: ctrl+o expands latest pending, then last finished card, accordion-style
// Owner: attach event loop
#[test]
fn ctrl_o_prefers_pending_and_collapses_others() {
    let (_directory, mut app) = test_app();
    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("done".into()),
        presentation: long_body_card().into(),
    });
    app.apply_event(AttachmentEvent::ToolStarted {
        key: Some("live".into()),
        card: long_body_card(),
    });
    sync_view(&mut app, 80, 40);

    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL,
    )));
    assert!(app.pending_tools["live"].expanded);
    assert!(!transcript_tool(&app, 0).expanded);

    app.apply_event(AttachmentEvent::ToolFinished {
        key: Some("live".into()),
        presentation: long_body_card().into(),
    });
    assert!(transcript_tool(&app, 1).expanded);
    assert!(!transcript_tool(&app, 0).expanded);

    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL,
    )));
    assert!(!transcript_tool(&app, 0).expanded);
    assert!(!transcript_tool(&app, 1).expanded);

    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL,
    )));
    assert!(!transcript_tool(&app, 0).expanded);
    assert!(transcript_tool(&app, 1).expanded);
}

// Covers: the open view follows the run's status file as the run finishes:
// state, activity, and the finished elapsed time replace the running ones.
// Owner: AttachmentApp::refresh
#[test]
fn refresh_follows_the_run_status_to_completion() {
    let (directory, mut app) = test_app();
    let status_path = directory.path().join(subagent::RESULT_FILE_NAME);
    std::fs::write(
        &status_path,
        r#"{"state": "running", "agent_id": "explorer", "started_at": 1700000000,
            "turns": 1, "last_activity": "assistant text"}"#,
    )
    .unwrap();
    assert!(app.refresh().unwrap());
    let running = header_rows(&mut app);
    // The running elapsed time counts from the wall clock; skip that row.
    assert_eq!(
        [&running[0], &running[2]],
        [
            "rho  attach abc123 · explorer · running",
            rho_sessions::title::WRITING
        ]
    );
    assert!(
        !app.refresh().unwrap(),
        "an unchanged status is not a change"
    );

    std::fs::write(
        &status_path,
        r#"{"state": "ok", "agent_id": "explorer", "started_at": 1700000000,
            "finished_at": 1700000065, "turns": 1, "last_activity": "complete",
            "result": "watchable answer"}"#,
    )
    .unwrap();
    assert!(app.refresh().unwrap());
    assert_eq!(
        header_rows(&mut app),
        [
            "rho  attach abc123 · explorer · ok",
            "turn 1 · 1m 05s",
            "complete",
        ]
    );
}

// Covers: a journal that spans an upgrade (its plan once a card keyed
// `acp-plan`, then recorded as a plan) shows one plan card, the latest.
// Owner: attach view replay of external agents' plans.
#[test]
fn an_agents_plan_replaces_its_card_from_an_older_journal() {
    use rho_protocol::{
        display::{ToolCard, ToolCardStatus, ToolFamily, ToolHeader},
        PlanEntry, PlanStatus,
    };

    let (_directory, mut app) = test_app();
    let entries = vec![PlanEntry {
        content: "Lint".into(),
        status: PlanStatus::InProgress,
    }];
    app.apply_event(AttachmentEvent::ToolStarted {
        key: Some("acp-plan".into()),
        card: ToolCard::new(
            ToolCardStatus::Running,
            ToolFamily::Form,
            ToolHeader::call("Plan", None),
        ),
    });
    app.apply_event(AttachmentEvent::Plan(entries.clone()));

    assert_eq!(
        (
            app.pending_order.clone(),
            app.pending_tools
                .get("acp-plan")
                .map(|entry| entry.presentation.clone()),
        ),
        (
            vec!["acp-plan".to_owned()],
            Some(rho_sessions::presentation::checklist::plan_card(&entries).into()),
        ),
    );
}
