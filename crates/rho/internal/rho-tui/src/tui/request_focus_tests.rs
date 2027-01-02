use pretty_assertions::assert_eq;
use ratatui::{backend::TestBackend, Terminal};
use rho_protocol::display::{ToolBody, ToolCard, ToolCardStatus, ToolFamily, ToolHeader};
use rho_sdk::{HostChoice, HostInputRequest, HostQuestion, SelectionMode, ToolCallId};

use super::*;
use crate::tui::{
    inline_shell::InlineShellMode,
    process_peek::Listed,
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

fn free_text_form() -> ComposerMode {
    let (reply, _) = tokio::sync::oneshot::channel();
    let choices = vec![HostChoice::new("cost", "cost")];
    let question = HostQuestion::new("why", "Why?", choices, SelectionMode::One)
        .unwrap()
        .allow_other();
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
        (true, KEY_HOLD, true, false),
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

// Covers: a paste for a prompt that a request interrupted, which may be a
// password, reaches neither the request nor the message; one for the message
// reaches the message.
// Owner: pure paste policy against an undrawn request, which a PTY cannot hit.
#[test]
fn a_paste_as_a_request_opens_never_answers_it() {
    for (from_prompt, message) in [(true, ""), (false, "sk-123")] {
        let mut app = test_app();
        if from_prompt {
            app.open_theme_picker().unwrap();
        }
        app.open_request(free_text_form());

        app.apply_external_paste("sk-123");

        assert_eq!(app.input_ui.text(), message, "from a prompt: {from_prompt}");
        let ComposerMode::Questionnaire(form) = app.input_ui.request_or_composer() else {
            panic!("the form stays open");
        };
        assert!(
            !form.active_text_entry_active(),
            "from a prompt: {from_prompt}"
        );
    }
}

// Covers: a dropped paste starts the pause again, also once it is over, so the
// `Enter` meant to send the paste does not answer the request.
// Owner: pure paste policy with an injected clock.
#[test]
fn enter_after_a_dropped_paste_never_answers() {
    for waited in [KEY_HOLD / 2, KEY_HOLD * 2] {
        let mut app = test_app();
        app.open_theme_picker().unwrap();
        app.open_request(confirm_form());
        let drawn = Instant::now();
        app.input_ui.mark_request_drawn(drawn);

        let pasted = drawn + waited;
        app.input_ui.mark_request_drawn(pasted);
        assert!(app.settle_request_paste("sk-123", pasted));

        let enter = key(KeyCode::Enter);
        let soon = pasted + KEY_HOLD / 2 + Duration::from_millis(1);
        assert!(app.settle_request_key(enter, soon), "after {waited:?}");
    }
}

// Covers: `Tab` right after a letter typed into a form, still pending as a
// paste burst, is the form's: that letter is no draft to go to.
// Owner: paste burst timing, which a PTY cannot hold open.
#[test]
fn an_answer_being_typed_is_no_draft() {
    let mut app = test_app();
    app.open_request(free_text_form());
    let drawn = Instant::now();
    app.input_ui.mark_request_drawn(drawn);
    let now = drawn + KEY_HOLD;

    assert!(!app.settle_request_key(key(KeyCode::Char('h')), now));
    assert!(app.handle_paste_burst_key_at(key(KeyCode::Char('h')), now));

    assert!(!app.input_ui.message_below_request());
    assert!(!app.settle_request_key(key(KeyCode::Tab), now));
    assert!(app.input_ui.composer().is_request());
}

// Covers: the line break of a paste that comes as single keys sends the answer
// so far, where a space the form does not take yet came before it.
// Owner: paste burst timing, which a PTY cannot hold open.
#[test]
fn a_pasted_line_break_after_a_space_never_answers() {
    let mut app = test_app();
    app.open_request(free_text_form());
    let now = Instant::now();
    assert!(app.handle_paste_burst_key_at(key(KeyCode::Char('h')), now));
    assert!(app.handle_paste_burst_key_at(key(KeyCode::Char('i')), now));
    assert!(!app.handle_paste_burst_key_at(key(KeyCode::Char(' ')), now));
    assert!(app.handle_paste_burst_key_at(key(KeyCode::Enter), now));
}

// Covers: `Tab` in a `!` command completes its path, so the `Enter` after it
// does not answer the request above.
// Owner: pure key policy
#[test]
fn tab_in_shell_mode_stays_in_the_command() {
    for (shell, in_message) in [
        (Some(InlineShellMode::ExcludeFromContext), true),
        (None, false),
    ] {
        let mut app = test_app();
        app.input_ui.set_shell_mode(shell);
        app.input_ui.set_text("cat src/ma".into());
        app.open_request(confirm_form());
        app.input_ui.mark_request_drawn(Instant::now() - KEY_HOLD);

        app.handle_request_tab(key(KeyCode::Tab), Instant::now());

        let message_has_keyboard = matches!(app.input_ui.composer(), ComposerMode::Input);
        assert_eq!(message_has_keyboard, in_message, "shell mode: {shell:?}");
    }
}

// Covers: right after a request closes only a plain `Tab` in the message is
// ignored: other keys and shell completion work at once, the screen is as
// without a request, and the next request has a whole pause of its own.
// Owner: pure key policy with an injected clock.
#[test]
fn a_closed_request_holds_back_only_tab() {
    let mut app = test_app();
    app.open_request(confirm_form());
    app.go_to_message();
    let closing = Instant::now();
    app.close_request();

    for code in [KeyCode::Char('h'), KeyCode::Enter, KeyCode::Esc] {
        assert!(!app.settle_request_key(key(code), closing), "{code:?}");
        assert!(!app.handle_request_tab(key(code), closing), "{code:?}");
    }
    assert_eq!(
        app.composer_frame(80, 24).lines,
        test_app().composer_frame(80, 24).lines
    );
    assert!(app.request_band_frame(80, 24, 1).is_none());
    app.input_ui
        .set_shell_mode(Some(InlineShellMode::ExcludeFromContext));
    assert!(!app.handle_request_tab(key(KeyCode::Tab), closing));
    app.input_ui.set_shell_mode(None);
    assert!(app.handle_request_tab(key(KeyCode::Tab), closing));

    app.open_request(confirm_form());
    let enter = key(KeyCode::Enter);
    assert!(app.settle_request_key(enter, closing + KEY_HOLD * 10));
    let drawn = closing + KEY_HOLD * 10;
    app.input_ui.mark_request_drawn(drawn);
    assert!(app.settle_request_key(enter, drawn));
    assert!(!app.settle_request_key(enter, drawn + KEY_HOLD));
}

/// The keyboard on the only card, which still runs, with `confirm_form`
/// waiting beside it.
fn form_beside_a_card(draft: &str) -> (App, Terminal<TestBackend>) {
    let mut app = test_app();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut card = ToolCard::new(
        ToolCardStatus::Running,
        ToolFamily::Default,
        ToolHeader::shell("$", Some("build".into())),
    );
    card.body = ToolBody::Lines(vec!["output".into()]);
    app.chat.tools.started(ToolCallId::new(), card);
    app.input_ui.set_text(draft.into());
    app.select_card(&mut terminal).unwrap();
    app.open_request(confirm_form());
    (app, terminal)
}

// Covers: Tab on the cards goes to the form whatever the draft would do with
// a Tab, and before the person could read the form it leaves the keyboard on
// the cards, not on a draft that the next Enter would send.
// Owner: pure key policy with an injected clock.
#[test]
fn tab_on_the_cards_goes_to_the_form_or_nowhere() {
    for draft in ["", "a message", "/compact"] {
        for (shown_for, answers) in [(Duration::ZERO, false), (KEY_HOLD, true)] {
            let (mut app, mut terminal) = form_beside_a_card(draft);
            app.input_ui.mark_request_drawn(Instant::now() - shown_for);

            app.handle_card_key(key(KeyCode::Tab), &mut terminal)
                .unwrap();

            let composer = app.input_ui.composer();
            assert_eq!(
                (composer.is_request(), app.chat.focus.on_cards()),
                (answers, !answers),
                "draft {draft:?}, shown for {shown_for:?}"
            );
        }
    }
}

// Covers: Esc on the cards goes to a draft, or without one to the form, which
// the next key pressed for the cards must not answer.
// Owner: pure key policy with an injected clock.
#[test]
fn leaving_the_cards_never_answers_the_form() {
    for (draft, at_form) in [("", true), ("a message", false)] {
        let (mut app, mut terminal) = form_beside_a_card(draft);
        app.input_ui
            .mark_request_drawn(Instant::now() - KEY_HOLD * 2);

        app.handle_card_key(key(KeyCode::Esc), &mut terminal)
            .unwrap();
        let used_up = app.settle_request_key(key(KeyCode::Enter), Instant::now());

        assert_eq!(
            (app.input_ui.composer().is_request(), used_up),
            (at_form, at_form),
            "draft {draft:?}"
        );
        assert!(app.input_ui.request_or_composer().is_request());
    }
}

// Covers: Ctrl+T works from the cards, and a form that waited there holds its
// keys once the list closes.
// Owner: pure key policy with an injected clock.
#[tokio::test]
async fn the_list_opened_from_the_cards_never_answers_the_form() {
    let ctrl_t = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
    let (mut app, _terminal) = form_beside_a_card("");
    app.input_ui
        .mark_request_drawn(Instant::now() - KEY_HOLD * 2);

    assert!(app.handle_dock_key(ctrl_t));
    assert!(app.sessions_view_open());
    assert!(app.handle_dock_key(ctrl_t));

    assert!(app.input_ui.composer().is_request());
    assert!(app.settle_request_key(key(KeyCode::Enter), Instant::now()));
}

// Covers: when the last card goes away on its own, the form doesn't take the
// keyboard, so an Enter meant for that card can't answer it.
// Owner: pure key policy; a PTY cannot press a key between the frames.
#[test]
fn a_form_stays_beside_when_the_last_card_goes_away() {
    let (mut app, mut terminal) = form_beside_a_card("");
    app.chat.tools.clear();

    terminal.draw(|frame| app.draw(frame)).unwrap();

    assert!(matches!(app.input_ui.composer(), ComposerMode::Input));
    assert!(app.input_ui.request_or_composer().is_request());
}

// Covers: once a form takes keys, a letter or paste it has no field for pauses
// its countdown wherever the text goes; one within the pause was not for it.
// Owner: pure key policy with an injected clock.
#[test]
fn text_a_form_cannot_use_still_pauses_its_countdown() {
    for from_prompt in [false, true] {
        for paste in [false, true] {
            for (wait, running) in [(Duration::ZERO, true), (KEY_HOLD, false)] {
                let mut app = test_app();
                let drawn = Instant::now();
                if from_prompt {
                    app.open_theme_picker().unwrap();
                }
                app.open_request(confirm_form());
                app.input_ui.mark_request_drawn(drawn);
                let ComposerMode::Questionnaire(form) = app.input_ui.request_or_composer_mut()
                else {
                    panic!("the form is open");
                };
                form.count_down_to_fallback(Duration::from_secs(60), drawn);

                if paste {
                    app.settle_request_paste("later", drawn + wait);
                } else {
                    app.settle_request_key(key(KeyCode::Char('l')), drawn + wait);
                }

                assert_eq!(
                    app.questionnaire_timeout_running(),
                    running,
                    "from a prompt: {from_prompt}, paste: {paste}, after {wait:?}"
                );
            }
        }
    }
}

// Covers: a first Ctrl+C counts only where it was pressed, so one in the
// message box never makes the next dismiss a form, nor one in a form the next
// quit rho.
// Owner: pure key policy across a focus change.
#[test]
fn a_first_ctrl_c_does_not_follow_the_keyboard() {
    let mut app = test_app();
    app.ctrl_c_streak = 1;
    app.open_request(confirm_form());
    assert_eq!(app.ctrl_c_streak, 0, "into the form");

    app.ctrl_c_streak = 1;
    app.go_to_message();
    assert_eq!(app.ctrl_c_streak, 0, "into the message box");
}

// Covers: the list of sessions gives the keyboard to a form that waited beside
// the message box. A first Ctrl+C in the message box before that must not make
// the next one dismiss the form.
// Owner: pure key policy across a focus change.
#[tokio::test]
async fn a_first_ctrl_c_does_not_last_through_the_list_of_sessions() {
    let mut app = test_app();
    app.open_request(confirm_form());
    app.go_to_message();
    app.ctrl_c_streak = 1;
    let ctrl_t = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert!(app.handle_dock_key(ctrl_t));

    assert!(app.handle_dock_key(ctrl_t));

    assert!(app.input_ui.composer().is_request());
    assert_eq!(app.ctrl_c_streak, 0);
}

// Covers: a request that comes while the list of sessions is open waits under
// it; once the list closes it takes the keyboard, but not from a draft, which
// stays as it was.
// Owner: pure focus policy; a PTY cannot time a request against the open list.
#[tokio::test]
async fn a_request_under_the_list_of_sessions_never_takes_a_drafts_keyboard() {
    let ctrl_t = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
    for (draft, request_has_keyboard) in [("", true), ("half a thought", false)] {
        let mut app = test_app();
        app.input_ui.set_text(draft.into());
        assert!(app.handle_dock_key(ctrl_t));
        app.open_request(confirm_form());
        assert!(app.sessions_view_open(), "{draft:?}");

        assert!(app.handle_dock_key(ctrl_t));

        assert!(app.input_ui.request_or_composer().is_request(), "{draft:?}");
        assert_eq!(
            app.input_ui.composer().is_request(),
            request_has_keyboard,
            "{draft:?}"
        );
        assert_eq!(app.input_ui.text(), draft);
    }
}

// Covers: looking at the list of sessions over a request that interrupted
// `/side` still ends in `/side`, whether the request closes under the list,
// where another may follow it, or after it; a draft in the message box, which
// the person was not at, changes nothing.
// Owner: pure focus policy across three owners of the keyboard.
#[tokio::test]
async fn a_look_at_the_list_of_sessions_still_leads_back_to_side() {
    let ctrl_t = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
    for (closes_under_list, another_follows) in [(true, false), (true, true), (false, false)] {
        let mut app = test_app();
        app.input_ui.set_text("half a thought".into());
        app.open_side_chat();
        app.open_request(confirm_form());
        assert!(app.handle_dock_key(ctrl_t));
        assert!(app.sessions_view_open());

        if closes_under_list {
            app.close_request();
        }
        if another_follows {
            app.open_request(confirm_form());
        }
        assert!(app.handle_dock_key(ctrl_t));
        if another_follows || !closes_under_list {
            assert!(app.input_ui.composer().is_request());
            app.close_request();
        }

        assert!(
            app.side_overlay_open(),
            "under list: {closes_under_list}, another: {another_follows}"
        );
    }
}

// Covers: Ctrl+C that closes a view over the session is the first of the two
// that quit only while the message box has the keyboard. A form or panel
// underneath must not inherit the first press.
// Owner: pure key policy across a focus change.
#[test]
fn ctrl_c_out_of_a_view_counts_only_over_the_message_box() {
    let mut app = test_app();
    let leave_view = |app: &mut App| {
        app.open_listed_process(
            "p1".into(),
            "make".into(),
            Listed {
                label: "running".into(),
                style: Default::default(),
                live: true,
                ran: None,
            },
        );
        app.route_peek_event(Event::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        app.ctrl_c_streak
    };
    let over_message = leave_view(&mut app);
    app.open_request(confirm_form());
    let over_form = leave_view(&mut app);

    let mut app = test_app();
    app.execute_background_command().unwrap();
    let over_panel = leave_view(&mut app);
    assert_eq!((over_message, over_form, over_panel), (1, 0, 0));
}

// Covers: a running turn checks the editor shortcut before dispatching panel
// keys. A popup must not let the editor take over the hidden draft.
// Owner: shortcut policy, without spawning an external process.
#[test]
fn a_panel_keeps_the_editor_shortcut_from_the_draft() {
    let mut app = test_app();
    let key = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
    assert!(app.external_editor_shortcut_matches(key));
    app.execute_background_command().unwrap();
    assert!(!app.external_editor_shortcut_matches(key));
}
