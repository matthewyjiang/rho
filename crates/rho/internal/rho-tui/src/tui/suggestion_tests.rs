use std::time::Instant;

use crossterm::event::KeyModifiers;
use pretty_assertions::assert_eq;
use rho_protocol::{QueuedMessage, SessionQueue, TurnId};
use rho_sdk::{HostChoice, HostInputRequest, HostQuestion, SelectionMode};

use super::*;
use crate::tui::{
    daemon_events::{Rest, TurnState},
    idle_input::{HeldOrigin, HeldTurn},
    inline_shell::InlineShellMode,
    questionnaire::{QuestionnaireComposer, QuestionnaireResponseChannel},
    request_focus::KEY_HOLD,
    tests::test_app,
    ChatMedia, ChatTextDocument, TurnPrompt,
};

const SUGGESTION: &str = "commit it, then read @src/main.rs";

fn tab() -> KeyEvent {
    KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
}

fn suggesting_app() -> App {
    let mut app = test_app();
    app.suggestion = Some(SUGGESTION.into());
    app
}

fn form() -> ComposerMode {
    let (reply, _) = tokio::sync::oneshot::channel();
    let choices = ["yes", "no"].map(|name| HostChoice::new(name, name));
    let question = HostQuestion::new("ok", "Publish?", choices.into(), SelectionMode::One).unwrap();
    ComposerMode::Questionnaire(QuestionnaireComposer::new(
        HostInputRequest::questionnaire("", vec![question]).unwrap(),
        QuestionnaireResponseChannel::new(reply),
    ))
}

// Covers: a suggestion of any width stays one row with `Tab` at the right
// edge, cut between characters, and gives way first in a narrow box.
// Owner: pure layout.
#[test]
fn a_suggestion_fills_one_row_up_to_tab() {
    for (suggestion, width, row) in [
        ("commit it", 16, "commit it    Tab"),
        ("commit it", 14, "commit it  Tab"),
        ("commit it", 13, "commit …  Tab"),
        ("提交并推送", 13, "提交并…   Tab"),
        ("ok 👨‍👩‍👧‍👦 done", 11, "ok 👨‍👩‍👧‍👦…  Tab"),
        ("commit it", 5, "  Tab"),
        ("commit it", 3, "Tab"),
    ] {
        let shown: String = suggestion_spans(suggestion, width)
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(shown, row, "{suggestion:?} in {width} cells");
    }
}

// Covers: the box offers no suggestion while it holds something, while
// something else has the keyboard or `Tab`, or while a message waits to be
// sent, which sending the suggestion would set going.
// Owner: pure policy; each state takes a PTY a scenario of its own.
#[test]
fn a_suggestion_waits_for_an_empty_box_and_an_idle_session() {
    type Arrange = fn(&mut App);
    let cases: [(&str, Arrange); 7] = [
        ("typed text", |app| app.input_ui.set_text("no".into())),
        ("an attachment", |app| {
            let document = ChatMedia::TextDocument(ChatTextDocument {
                name: "a.txt".into(),
                mime: "text/plain".into(),
                body: "a".into(),
                truncated: false,
                warnings: Vec::new(),
            });
            app.input_ui.push_ready_attachment(document, None);
        }),
        ("shell mode", |app| {
            app.input_ui
                .set_shell_mode(Some(InlineShellMode::ExcludeFromContext));
        }),
        ("a running turn", App::begin_provider_turn_ui),
        ("a queued message", |app| {
            let next = QueuedMessage::new(
                TurnId::new("next"),
                "next",
                /*attachments*/ 0,
                /*from*/ None,
            );
            let queue = SessionQueue::new(/*held*/ true, vec![next], /*problem*/ None);
            app.pending.set_queue(queue);
        }),
        ("a held message", |app| {
            app.held_turns.push_back(HeldTurn {
                turn: TurnPrompt::standard("next".into(), "next".into()),
                media: Vec::new(),
                paste_segments: Vec::new(),
                origin: HeldOrigin::Composer,
            });
        }),
        ("a question the person stepped out of", |app| {
            app.open_request(form());
            app.go_to_message();
        }),
    ];
    assert_eq!(suggesting_app().offered_suggestion(), Some(SUGGESTION));
    for (name, arrange) in cases {
        let mut app = suggesting_app();
        arrange(&mut app);
        let before = app.input_ui.text().to_owned();

        let taken = app.handle_suggestion_key(tab());

        assert_eq!(
            (app.offered_suggestion(), taken, app.input_ui.text()),
            (None, false, before.as_str()),
            "{name}"
        );
    }
}

// Covers: a suggestion is no draft until `Tab`, which types all of it with
// the caret at its end and no menu open, as one undo step that leaves the
// suggestion standing.
// Owner: pure composer state; the draft and undo history are not on screen.
#[test]
fn tab_makes_the_suggestion_typed_text() {
    let mut app = suggesting_app();
    assert!(app.message_box().is_empty());

    assert!(app.handle_suggestion_key(tab()));

    assert_eq!(
        (app.input_ui.text(), app.input_ui.cursor()),
        (SUGGESTION, SUGGESTION.chars().count())
    );
    assert!(app.active_palette().is_none());
    app.undo_input();
    assert_eq!(
        (app.input_ui.text(), app.offered_suggestion()),
        ("", Some(SUGGESTION))
    );
}

// Covers: a `Tab` held down as a question closes does not take a suggestion
// that comes while it is held; one pressed after a pause does.
// Owner: pure key policy with an injected clock.
#[test]
fn a_tab_held_for_a_question_does_not_take_the_suggestion() {
    let mut app = test_app();
    app.open_request(form());
    app.go_to_message();
    let closing = Instant::now();
    app.close_request();

    for repeat in 1..=4 {
        assert!(app.handle_request_tab(tab(), closing + KEY_HOLD / 2 * repeat));
    }
    app.suggestion = Some(SUGGESTION.into());
    assert!(app.handle_request_tab(tab(), closing + KEY_HOLD / 2 * 5));

    assert!(!app.handle_request_tab(tab(), closing + KEY_HOLD * 5));
}

// Covers: a suggestion does not outlive its turn or its session's
// attachment, also when the daemon could not withdraw it.
// Owner: daemon transcript (session state).
#[tokio::test]
async fn a_suggestion_ends_with_its_turn_and_its_session() {
    for state in [
        TurnState::Queued,
        TurnState::Running,
        // A message that waited may go into the box now.
        TurnState::Resting(Rest::Interrupted, None),
        TurnState::Resting(Rest::Unfollowed, None),
    ] {
        let mut app = suggesting_app();
        app.show_daemon_turn(state.clone()).await;
        assert_eq!(app.suggestion, None, "{state:?}");
    }
    let mut app = suggesting_app();
    app.show_daemon_turn(TurnState::Resting(Rest::Ready, None))
        .await;
    assert_eq!(app.offered_suggestion(), Some(SUGGESTION));
    app.clear_daemon_transcript();
    assert_eq!(app.suggestion, None);
}
