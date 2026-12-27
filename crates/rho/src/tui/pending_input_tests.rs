use std::collections::VecDeque;
use std::time::Instant;

use ratatui::text::Line;
use rho_protocol::{QueuedMessage, SessionQueue};

use super::*;
use crate::tui::{tests::test_app, Entry, StreamKind};

fn prompt(text: &str) -> QueuedPrompt {
    QueuedPrompt {
        prompt: text.into(),
        display_prompt: text.into(),
        paste_segments: Vec::new(),
        media: Vec::new(),
    }
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn queue(turns: &[&str]) -> SessionQueue {
    let messages = turns.iter().map(|text| {
        QueuedMessage::new(
            TurnId::new(*text),
            *text,
            /*attachments*/ 0,
            /*from*/ None,
        )
    });
    SessionQueue::new(
        /*held*/ false,
        messages.collect(),
        /*problem*/ None,
    )
}

fn line_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

#[test]
fn alt_up_takes_the_latest_steer_first_and_keeps_what_is_typed() {
    let mut app = test_app();
    app.input_ui.set_text("draft".to_string());
    app.pending.set_queue(queue(&["future turn"]));
    app.pending
        .steering_prompts_mut()
        .push_back(prompt("first steer"));
    app.pending
        .steering_prompts_mut()
        .push_back(prompt("latest steer"));

    assert!(app.handle_pending_input_key(key(KeyCode::Up, KeyModifiers::ALT)));

    assert_eq!(app.input_ui.text(), "latest steer\n\ndraft");
    assert_eq!(
        *app.pending.steering_prompts(),
        VecDeque::from([prompt("first steer")])
    );
    assert!(app.pending.input_action().is_none());
}

#[test]
fn alt_up_requests_retraction_for_accepted_steer() {
    let mut app = test_app();
    let id = rho_sdk::SteeringId::new();
    app.pending
        .accepted_steering_mut()
        .push_back(AcceptedSteering {
            id: id.clone(),
            prompt: prompt("retract me"),
            delivered: false,
            in_doubt: false,
        });

    app.handle_pending_input_key(key(KeyCode::Up, KeyModifiers::ALT));

    assert!(matches!(
        app.pending.input_action(),
        Some(PendingInputAction::EditAccepted {
            id: ref action_id,
            ..
        }) if action_id == &id
    ));
    assert!(app.input_ui.text().is_empty());
    assert_eq!(app.pending.accepted_steering().len(), 1);
}

#[test]
fn applied_event_preserves_selection_of_a_later_pending_item() {
    let mut app = test_app();
    let applied = rho_sdk::SteeringId::new();
    app.pending
        .accepted_steering_mut()
        .push_back(AcceptedSteering {
            id: applied.clone(),
            prompt: prompt("first steer"),
            delivered: false,
            in_doubt: false,
        });
    app.pending
        .accepted_steering_mut()
        .push_back(AcceptedSteering {
            id: rho_sdk::SteeringId::new(),
            prompt: prompt("second steer"),
            delivered: false,
            in_doubt: false,
        });
    app.pending.set_queue(queue(&["next turn", "future turn"]));
    app.pending.input_panel_mut().focused = true;
    app.pending.input_panel_mut().selected = 3;

    app.record_applied_steering(&[applied]);
    app.show_queue(queue(&["future turn"]));

    let selected: Vec<_> = app
        .pending_input_lines(80)
        .iter()
        .map(line_text)
        .filter(|line| line.contains('▸'))
        .collect();
    assert_eq!(selected.len(), 1);
    assert!(selected[0].contains("future turn"), "{selected:?}");
    assert!(matches!(
        app.history.entries(),
        [Entry::User(text)] if text == "first steer"
    ));
}

#[test]
fn backspace_removes_the_selected_message() {
    let mut app = test_app();
    app.pending.set_queue(queue(&["first", "second"]));

    app.handle_pending_input_key(key(KeyCode::Char('q'), KeyModifiers::ALT));
    app.handle_pending_input_key(key(KeyCode::Up, KeyModifiers::NONE));
    app.handle_pending_input_key(key(KeyCode::Backspace, KeyModifiers::NONE));

    assert!(matches!(
        app.pending.input_action(),
        Some(PendingInputAction::RemoveQueued(turn)) if *turn == TurnId::new("first")
    ));
}

// Covers: Del in the list of sessions, opened with Ctrl+T while the queue had
// the keys, asks about a session and does not discard a queued message.
// Owner: interactive TUI pending-input
#[tokio::test]
async fn the_queue_takes_no_keys_under_the_list_of_sessions() {
    let mut app = test_app();
    app.pending.set_queue(queue(&["queued"]));
    app.handle_pending_input_key(key(KeyCode::Char('q'), KeyModifiers::ALT));
    assert!(app.handle_sessions_key(key(KeyCode::Char('t'), KeyModifiers::CONTROL)));

    assert!(!app.handle_pending_input_key(key(KeyCode::Delete, KeyModifiers::NONE)));

    assert!(app.pending.input_action().is_none());
}

// Covers: a rejected retraction must wait for SteeringApplied before changing the transcript.
// Owner: interactive TUI pending-input
#[test]
fn already_applied_retraction_keeps_the_live_stream_intact() {
    let mut app = test_app();
    let id = rho_sdk::SteeringId::new();
    app.pending
        .accepted_steering_mut()
        .push_back(AcceptedSteering {
            id: id.clone(),
            prompt: prompt("keep me"),
            delivered: false,
            in_doubt: false,
        });
    app.streams.current_stream_kind = Some(StreamKind::Assistant);
    app.streams
        .push_delta(StreamKind::Assistant, "held assistant tail", Instant::now());
    app.finish_steering_retraction(
        id,
        /*edit_prompt*/ None,
        Ok(rho_sdk::SteeringRetraction::AlreadyApplied),
    );

    assert_eq!(app.pending.accepted_steering().len(), 1);
    assert!(app.history.entries().is_empty());
    assert!(!app.streams.hold.is_empty());
    assert_eq!(app.streams.current_stream_kind, Some(StreamKind::Assistant));
}

// Covers: a late or empty SteeringApplied must not cut a live post-steer stream
// Owner: interactive TUI pending-input
#[test]
fn late_applied_event_does_not_cut_a_live_stream() {
    let mut app = test_app();
    app.streams.current_stream_kind = Some(StreamKind::Assistant);
    app.streams
        .push_delta(StreamKind::Assistant, "post-steer reply", Instant::now());

    app.record_applied_steering(&[rho_sdk::SteeringId::new()]);

    assert!(app.history.entries().is_empty());
    assert!(!app.streams.hold.is_empty());
    assert_eq!(app.streams.current_stream_kind, Some(StreamKind::Assistant));
}

// Covers: with a subagent, a live process, and a queued message all on screen,
// the rendered frame must place pending input *below* both activity rails so a
// queued prompt sits next to the composer it will feed. This walks the real
// frame, so it fails if the paint order and the layout geometry ever disagree.
// Owner: interactive TUI pending-input
#[test]
fn pending_input_renders_below_subagent_and_process_rails() {
    use crate::{
        subagent::{RunState, RunStatus},
        tools::process::{LiveProcessSummary, State},
    };

    let mut app = test_app();
    app.agent_rail.ingest_runs(
        vec![crate::tools::agent::SubagentSnapshot {
            prior_notices: Vec::new(),
            persistence: crate::session::SessionPersistence::Saved,
            id: "run-1".into(),
            agent_id: "explorer".into(),
            title: None,
            elapsed: std::time::Duration::from_secs(3),
            done: false,
            status: RunStatus {
                state: RunState::Running,
                last_activity: Some("read".into()),
                ..RunStatus::default()
            },
        }],
        &std::collections::HashMap::new(),
    );
    app.process_panel.ingest(vec![LiveProcessSummary {
        process_id: "proc-1".into(),
        command: "cargo build".into(),
        state: State::Running,
        elapsed_seconds: 5,
        quiet_seconds: None,
        exit_code: None,
    }]);
    app.pending.set_queue(queue(&["queued follow up"]));

    let rendered = app
        .active_lines_at_for_height(80, 24, Instant::now())
        .iter()
        .map(line_text)
        .collect::<Vec<_>>();
    let row_of = |needle: &str| {
        rendered
            .iter()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("{needle:?} missing from frame:\n{}", rendered.join("\n")))
    };

    let subagent_row = row_of("explorer");
    let process_row = row_of("cargo build");
    let pending_row = row_of("queued follow up");
    assert!(
        subagent_row < process_row && process_row < pending_row,
        "expected subagent < process < pending, got {subagent_row} / {process_row} / \
         {pending_row}:\n{}",
        rendered.join("\n")
    );
}
