use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rho_sdk::{HostChoice, HostInputRequest, HostInputResponse, HostQuestion, SelectionMode};

use crate::tui::questionnaire::QuestionnaireComposer;

use super::*;

fn choice(label: &str) -> HostChoice {
    HostChoice::new(label, label)
}

fn choice_question(id: &str) -> HostQuestion {
    HostQuestion::new(
        id,
        format!("{id}?"),
        vec![choice("alpha"), choice("beta")],
        SelectionMode::One,
    )
    .unwrap()
}

fn confirm_question(id: &str) -> HostQuestion {
    HostQuestion::new(
        id,
        format!("{id}?"),
        vec![HostChoice::new("yes", "yes"), HostChoice::new("no", "no")],
        SelectionMode::One,
    )
    .unwrap()
}

fn host_request(questions: Vec<HostQuestion>) -> HostInputRequest {
    HostInputRequest::questionnaire("", questions).unwrap()
}

#[test]
fn enter_advances_questions_and_submits_only_on_the_last() {
    let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
    let mut app = test_app();
    app.input_ui
        .set_composer(ComposerMode::Questionnaire(QuestionnaireComposer::new(
            host_request(vec![choice_question("first"), confirm_question("second")]),
            QuestionnaireResponseChannel::new(reply_tx),
        )));
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);

    assert!(app.handle_questionnaire_key(enter).unwrap());
    assert!(
        matches!(app.input_ui.composer(), ComposerMode::Questionnaire(_)),
        "enter on the first question must not submit the form"
    );
    assert!(reply_rx.try_recv().is_err());

    assert!(app.handle_questionnaire_key(enter).unwrap());
    assert!(matches!(app.input_ui.composer(), ComposerMode::Input));
    assert_eq!(
        reply_rx.try_recv(),
        Ok(QuestionnaireReply::Answer(
            HostInputResponse::new()
                .answer("first", ["alpha"])
                .answer("second", ["yes"])
        ))
    );
}

// Covers: answering or dismissing a form leaves what the message box holds.
// Owner: interactive TUI; `!` shell mode, which the PTY scenario's draft lacks.
#[test]
fn resolving_a_questionnaire_keeps_the_draft_and_its_shell_mode() {
    let dismiss = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    for keys in [vec![KeyEvent::from(KeyCode::Enter)], vec![dismiss; 2]] {
        let (reply_tx, _reply_rx) = tokio::sync::oneshot::channel();
        let mut app = test_app();
        app.input_ui
            .set_shell_mode(Some(InlineShellMode::ExcludeFromContext));
        app.input_ui.set_text("git log".into());
        app.input_ui
            .set_composer(ComposerMode::Questionnaire(QuestionnaireComposer::new(
                host_request(vec![choice_question("choice")]),
                QuestionnaireResponseChannel::new(reply_tx),
            )));

        for key in keys {
            app.handle_questionnaire_key(key).unwrap();
        }

        assert_eq!(
            (app.input_ui.shell_mode(), app.input_ui.text()),
            (Some(InlineShellMode::ExcludeFromContext), "git log")
        );
        assert!(matches!(app.input_ui.composer(), ComposerMode::Input));
    }
}
