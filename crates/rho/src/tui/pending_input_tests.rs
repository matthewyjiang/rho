use std::time::Instant;

use ratatui::text::Line;
use rho_protocol::{QueuedMessage, SessionQueue};

use super::*;
use crate::tui::tests::test_app;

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

// Covers: a message sent to go on after a stop hides that the turn is to read
// those behind it; once it read them, the panel has another message selected
// than the person chose, and Enter or Delete acts on that.
// Owner: interactive TUI pending-input
#[test]
fn a_read_steer_leaves_a_later_message_selected() {
    let mut app = test_app();
    let mut waiting = queue(&["next turn", "first steer", "second steer", "future turn"]);
    for steer in &mut waiting.messages[1..3] {
        *steer = steer.clone().steering();
    }
    app.show_queue(waiting);
    assert_eq!(app.pending_steers(), 2);
    app.pending.input_panel_mut().focused = true;
    app.pending.input_panel_mut().selected = 3;

    app.show_read(&TurnId::new("first steer"));
    app.show_read(&TurnId::new("second steer"));
    app.show_queue(queue(&["next turn", "future turn"]));
    app.handle_pending_input_key(key(KeyCode::Backspace, KeyModifiers::NONE));

    assert!(matches!(
        app.pending.input_action(),
        Some(PendingInputAction::Remove(turn)) if *turn == TurnId::new("future turn")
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
        Some(PendingInputAction::Remove(turn)) if *turn == TurnId::new("first")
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

// Covers: with a subagent, a live process, and a queued message all on screen,
// the rendered frame must place pending input *below* both activity rails so a
// queued prompt sits next to the composer it will feed. This walks the real
// frame, so it fails if the paint order and the layout geometry ever disagree.
// Owner: interactive TUI pending-input
#[test]
fn pending_input_renders_below_subagent_and_process_rails() {
    use crate::tools::process::{LiveProcessSummary, State};
    use rho_other_agents::subagent::{RunState, RunStatus};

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

// Covers: a hidden sender taking a row or the action meant for your message.
// Owner: interactive TUI pending-input
#[test]
fn private_bot_chat_lists_only_your_pending_messages_until_details_open() {
    use crate::app::bot::SavedTalk;
    use rho_protocol::{MessageOrigin, RhoNotice};

    let mut app = test_app();
    app.show_bot_talk(Some(SavedTalk::chat_with("Pip")));
    let mut waiting = queue(&["task finished", "keep going"]);
    waiting.messages[0].from = Some(MessageOrigin::rho(RhoNotice::Notification));
    waiting.messages = waiting
        .messages
        .into_iter()
        .map(QueuedMessage::steering)
        .collect();
    app.show_queue(waiting);

    let frame = |app: &mut App| {
        app.active_lines_at_for_height(80, 24, Instant::now())
            .iter()
            .map(line_text)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let plain = frame(&mut app);
    assert!(!plain.contains("task finished"));
    assert!(plain.contains("1 steer") && plain.contains("keep going"));
    app.handle_pending_input_key(key(KeyCode::Char('q'), KeyModifiers::ALT));
    app.toggle_bot_details();
    let details = frame(&mut app);
    assert!(details.contains("2 steers") && details.contains("task finished"));
    assert!(details
        .lines()
        .any(|line| line.starts_with('▸') && line.contains("keep going")));
    app.toggle_bot_details();
    app.handle_pending_input_key(key(KeyCode::Home, KeyModifiers::NONE));
    app.handle_pending_input_key(key(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(matches!(
        app.pending.input_action(),
        Some(PendingInputAction::Remove(turn)) if *turn == TurnId::new("keep going")
    ));
}
