use pretty_assertions::assert_eq;
use rho_sdk::{HostChoice, HostInputRequest, HostQuestion, SelectionMode};

use super::*;
use crate::tui::{
    questionnaire::{QuestionnaireComposer, QuestionnaireResponseChannel},
    tests::test_app,
};

fn confirm_form() -> ComposerMode {
    let (reply, _) = tokio::sync::oneshot::channel();
    let choices = ["yes", "no"].map(|name| HostChoice::new(name, name));
    let question = HostQuestion::new("ok", "Publish?", choices.into(), SelectionMode::One).unwrap();
    ComposerMode::Questionnaire(QuestionnaireComposer::new(
        HostInputRequest::questionnaire("", vec![question]).unwrap(),
        QuestionnaireResponseChannel::new(reply),
    ))
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

// Covers: a key pressed before a request was drawn, or within the pause that
// ends typing, never reaches it, and each such key starts the pause again;
// after it the request answers to its keys.
// Owner: pure key policy with an injected clock; a PTY cannot time keys
// against the frame a request is first drawn in.
#[test]
fn keys_of_typing_under_way_never_reach_a_new_request() {
    let mut app = test_app();
    let drawn = Instant::now();
    app.open_request(confirm_form());
    let enter = key(KeyCode::Enter);

    assert!(app.settle_request_key(enter, drawn + KEY_HOLD * 10));
    app.input_ui.mark_request_drawn(drawn);
    let nearly = KEY_HOLD - Duration::from_millis(1);
    assert!(app.settle_request_key(enter, drawn + nearly));
    assert!(app.settle_request_key(enter, drawn + nearly * 2));
    assert!(!app.settle_request_key(enter, drawn + nearly * 2 + KEY_HOLD));
}

// Covers: text typed as a request opens, or that it has no use for, takes
// the keyboard to the message box, unless another prompt was open, whose
// text may be a password.
// Owner: pure key policy with an injected clock.
#[test]
fn text_a_request_cannot_mean_goes_to_the_message_and_never_from_a_prompt() {
    for (from_prompt, wait, ignored, in_message) in [
        (false, Duration::ZERO, false, true),
        (false, KEY_HOLD, false, true),
        (true, Duration::ZERO, true, false),
        (true, KEY_HOLD, false, false),
    ] {
        let mut app = test_app();
        let drawn = Instant::now();
        if from_prompt {
            app.open_theme_picker().unwrap();
        }
        app.open_request(confirm_form());
        app.input_ui.mark_request_drawn(drawn);

        let used_up = app.settle_request_key(key(KeyCode::Char('h')), drawn + wait);

        assert_eq!(
            (
                used_up,
                matches!(app.input_ui.composer(), ComposerMode::Input)
            ),
            (ignored, in_message),
            "from a prompt: {from_prompt}, after {wait:?}"
        );
    }
}
