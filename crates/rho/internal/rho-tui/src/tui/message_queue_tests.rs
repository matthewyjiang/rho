use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;
use rho_protocol::{MessageOrigin, QueuedMessage, TurnId};

use super::*;
use crate::tui::{pending_input::PendingInputAction, tests::test_app};

fn message(turn: &str, from: Option<MessageOrigin>) -> QueuedMessage {
    QueuedMessage::new(TurnId::new(turn), turn, /*attachments*/ 0, from)
}

fn queue(held: bool, turns: &[&str]) -> SessionQueue {
    let messages = turns.iter().map(|turn| message(turn, /*from*/ None));
    SessionQueue::new(held, messages.collect(), /*problem*/ None)
}

/// The message the edit key takes back.
fn edited(app: &mut App) -> Option<String> {
    app.recall_latest_pending_input();
    match app.pending.take_input_action() {
        Some(PendingInputAction::Edit(turn)) => Some(turn.as_str().to_owned()),
        _ => None,
    }
}

// Covers: the edit key takes the last of the messages that wait for the
// person, which would run ahead of the others once sent again, or another
// session's message instead of the person's own, or a message for later
// instead of the one sent for the turn under way.
// Owner: which queued message the edit key takes
#[test]
fn the_edit_key_takes_the_message_to_go_on_with() {
    let mut app = test_app();
    app.show_queue(queue(/*held*/ true, &["first", "last"]));
    assert_eq!(edited(&mut app).as_deref(), Some("first"));

    let session =
        MessageOrigin::session(rho_protocol::SessionId::new("other"), /*title*/ None);
    let mut runs_on = queue(/*held*/ false, &["first", "last"]);
    runs_on.messages.push(message("theirs", Some(session)));
    app.show_queue(runs_on.clone());
    assert_eq!(edited(&mut app).as_deref(), Some("last"));

    let steer = |turn| message(turn, /*from*/ None).steering();
    let steers = [steer("steer"), steer("later steer")];
    runs_on.messages.splice(..0, steers);
    app.show_queue(runs_on);
    assert_eq!(edited(&mut app).as_deref(), Some("later steer"));
}

// Covers: the edit key, or Enter in the panel, moves an agent's message into
// the message box, from where it goes out again as the person's own.
// Owner: which queued message the edit key takes
#[test]
fn an_agents_message_can_only_be_removed() {
    let session =
        MessageOrigin::session(rho_protocol::SessionId::new("other"), /*title*/ None);
    let theirs = message("theirs", Some(session)).steering();
    let mut app = test_app();
    let mut waiting = queue(/*held*/ true, &["first", "last"]);
    waiting.messages.insert(0, theirs.clone());
    app.show_queue(waiting);
    assert_eq!(edited(&mut app).as_deref(), Some("first"));

    app.show_queue(SessionQueue::new(
        /*held*/ true,
        vec![theirs],
        /*problem*/ None,
    ));
    assert_eq!(edited(&mut app), None);
    let mut press = |code, modifiers| {
        app.handle_pending_input_key(KeyEvent::new(code, modifiers));
        app.pending.take_input_action()
    };
    press(KeyCode::Char('q'), KeyModifiers::ALT);
    assert!(press(KeyCode::Enter, KeyModifiers::NONE).is_none());
    assert!(matches!(
        press(KeyCode::Backspace, KeyModifiers::NONE),
        Some(PendingInputAction::Remove(turn)) if turn == TurnId::new("theirs")
    ));
}
