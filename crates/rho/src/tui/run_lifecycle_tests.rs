use crate::tui::{
    activity::JumpChipState, pending_input::AcceptedSteering, tests::test_app, QueuedPrompt,
};

fn prompt(text: &str) -> QueuedPrompt {
    QueuedPrompt {
        prompt: text.into(),
        display_prompt: text.into(),
        paste_segments: Vec::new(),
        media: Vec::new(),
    }
}

// Covers: a steer the turn never read is dropped at its end, or replaces what
// the person typed meanwhile, or is out of order.
// Owner: unread steers
#[test]
fn unread_steers_are_kept_to_send_or_come_back_above_the_message_box() {
    let mut app = test_app();
    app.input_ui.set_text("draft".to_string());
    app.input_ui.set_cursor(app.input_char_len());
    app.pending
        .accepted_steering_mut()
        .push_back(AcceptedSteering {
            id: rho_sdk::SteeringId::new(),
            prompt: prompt("accepted steer"),
            delivered: false,
            in_doubt: false,
        });
    app.pending
        .steering_prompts_mut()
        .push_back(prompt("local steer"));

    // A completed turn: they wait to be sent, and the message box is the
    // person's.
    app.keep_unread_steers();
    let unsent: Vec<_> = app.pending.unsent().map(|steer| &steer.prompt).collect();
    assert_eq!(unsent, ["accepted steer", "local steer"]);
    assert_eq!(app.input_ui.text(), "draft");

    app.give_back_unread_steers();

    assert_eq!(
        app.input_ui.text(),
        "accepted steer\n\nlocal steer\n\ndraft"
    );
    assert!(app.pending.is_empty());
    assert_eq!(app.input_ui.cursor(), app.input_char_len());
}

// Covers: a steer the turn may have read unseen is sent again, or takes a
// later one, which the TUI followed throughout, back with it.
// Owner: unread steers (PTY `steer_after_reset` covers the reset itself)
#[test]
fn only_a_steer_that_may_have_been_read_unseen_comes_back_after_a_completed_turn() {
    let mut app = test_app();
    let accept = |app: &mut crate::tui::App, text: &str| {
        let steer = AcceptedSteering {
            id: rho_sdk::SteeringId::new(),
            prompt: prompt(text),
            delivered: false,
            in_doubt: false,
        };
        app.pending.accepted_steering_mut().push_back(steer);
    };
    accept(&mut app, "before the gap");
    app.pending.doubt_accepted_steering();
    accept(&mut app, "after the gap");

    app.keep_unread_steers();

    let unsent: Vec<_> = app.pending.unsent().map(|steer| &steer.prompt).collect();
    assert_eq!(unsent, ["after the gap"]);
    assert_eq!(app.input_ui.text(), "before the gap");
}

// Covers: a turn that finishes while the user is scrolled up flags the jump
// chip until they return to bottom or the next turn starts. A turn finished at
// the bottom, and failed / cancelled / abandoned turns (which end via
// end_busy_ui), must not flag it as "response ready".
// Owner: behavior (turn-finished attention cue)
#[test]
fn turn_finished_while_scrolled_up_flags_jump_chip() {
    for (case, scrolled_up, finished, expected) in [
        ("scrolled up", true, true, JumpChipState::ResponseReady),
        ("at bottom", false, true, JumpChipState::Neutral),
        ("failed", true, false, JumpChipState::Neutral),
    ] {
        let mut app = test_app();
        app.begin_provider_turn_ui();
        if scrolled_up {
            app.history.scroll_chrome_mut().set_top_line(100, 10, 0);
        }

        if finished {
            app.end_provider_turn_ui();
        } else {
            app.end_busy_ui();
            assert!(!app.turn_finished_attention, "{case}");
        }

        assert_eq!(app.jump_chip_state(), expected, "{case}");
    }
}

#[test]
fn returning_to_bottom_expires_turn_finished_attention() {
    let mut app = test_app();
    app.begin_provider_turn_ui();
    app.history.scroll_chrome_mut().set_top_line(100, 10, 0);
    app.end_provider_turn_ui();
    assert!(app.turn_finished_attention);

    app.history.scroll_chrome_mut().scroll_to_bottom();
    app.settle_turn_finished_attention();

    assert!(!app.turn_finished_attention);
    assert_eq!(app.jump_chip_state(), JumpChipState::Neutral);
}

#[test]
fn next_turn_start_clears_turn_finished_attention() {
    let mut app = test_app();
    app.begin_provider_turn_ui();
    app.history.scroll_chrome_mut().set_top_line(100, 10, 0);
    app.end_provider_turn_ui();
    assert!(app.turn_finished_attention);

    app.begin_provider_turn_ui();

    assert!(!app.turn_finished_attention);
}
