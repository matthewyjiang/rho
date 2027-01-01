use std::time::Duration;

use crate::tui::{app_state::SessionUiPhase, tests::test_app, turn_end::TurnReceipt};
use rho_sessions::presentation::view_model_event::ViewModelEvent;

// Covers: a new step drops what the last one streamed.
// Owner: tui transcript events
#[test]
fn step_started_clears_stream_state() {
    let mut app = test_app();
    app.chat.streams.assistant_stream.push_delta("current");
    app.chat.streams.reasoning_stream.push_delta("reasoning");

    assert!(app
        .record_agent_event(ViewModelEvent::StepStarted(2))
        .is_none());

    assert!(app.chat.streams.assistant_stream.is_empty());
    assert!(app.chat.streams.reasoning_stream.is_empty());
    assert_eq!(app.turn.session_ui(), SessionUiPhase::ProviderTurn);
}

// Covers: a turn cut short stamps its receipt on this turn's assistant row, not
// an earlier reply or a later notice.
// Owner: pure unit (turn receipt attachment)
#[test]
fn attach_turn_receipt_stamps_current_turn_assistant() {
    let mut app = test_app();
    app.chat
        .push_transcript_entry(crate::tui::Entry::Assistant("previous".into()));
    app.chat
        .push_transcript_entry(crate::tui::Entry::User("prompt".into()));
    app.chat.turn_start = Some(app.chat.len());
    app.chat
        .push_transcript_entry(crate::tui::Entry::Assistant("answer".into()));
    app.chat
        .push_transcript_entry(crate::tui::Entry::Notice("after".into()));

    app.chat
        .attach_turn_receipt(TurnReceipt::token_limit(Duration::from_secs(15)));

    assert!(matches!(
        app.chat.entries(),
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
    app.chat
        .push_transcript_entry(crate::tui::Entry::User("prompt".into()));
    app.chat.turn_start = Some(app.chat.len());

    app.chat
        .attach_turn_receipt(TurnReceipt::token_limit(Duration::from_millis(1_500)));

    assert!(matches!(
        app.chat.entries(),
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
    app.chat
        .push_transcript_entry(crate::tui::Entry::Assistant("previous".into()));

    app.chat
        .attach_turn_receipt(TurnReceipt::token_limit(Duration::from_secs(4)));

    assert!(matches!(
        app.chat.entries(),
        [
            crate::tui::Entry::Assistant(previous),
            crate::tui::Entry::Assistant(summary)
        ] if previous.text == "previous"
            && previous.receipt.is_none()
            && summary.text.is_empty()
            && summary.receipt == Some(TurnReceipt::token_limit(Duration::from_secs(4)))
    ));
}
