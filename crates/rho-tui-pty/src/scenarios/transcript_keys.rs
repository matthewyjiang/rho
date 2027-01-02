//! The transcript from the keyboard: from message to message, and its cards.

use anyhow::{ensure, Result};

use super::{
    assert_helpers::wait_for_turn_completion_after, release_fixture, DEFAULT_SIZE, SETTLE, STARTUP,
    STREAM,
};
use crate::{
    keys::Key,
    scenario::{Scenario, Step},
    PtyHarness,
};

const REPLY_RELEASE: &str = ".rho-fixture-release-reply";
/// What the held command below waits for.
const QUESTION_RELEASE: &str = ".rho-fixture-release-question";

/// The first row of the transcript says `text`.
fn wait_for_top_row(harness: &mut PtyHarness, text: &str) -> Result<()> {
    harness.wait_for_screen(&format!("{text:?} on the first row"), SETTLE, |screen| {
        screen
            .rows_text()
            .first()
            .is_some_and(|row| row.trim() == text)
    })
}

// Covers: the previous, next and top keys land with the message on the first
// row, whole pages apart; the view stays there while the reply grows; after
// the last message the next key follows the end again.
// Owner: interactive TUI (PTY).
pub(super) const MESSAGE_JUMPS_SCENARIO: Scenario = Scenario::new(
    "message_jumps",
    "Go from message to message and to the top while a reply streams in",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("fixture bulk one"),
        Step::Custom(|harness| {
            wait_for_turn_completion_after(harness, "fixture bulk one line 180")
        }),
        Step::SubmitText("fixture bulk two"),
        Step::Custom(|harness| {
            wait_for_turn_completion_after(harness, "fixture bulk two line 180")
        }),
        Step::SubmitText("fixture gated reply"),
        Step::WaitText {
            text: "reply waiting for release",
            timeout: STREAM,
        },
        Step::Phase("back"),
        Step::Key(Key::AltPageUp),
        Step::Custom(|harness| wait_for_top_row(harness, "fixture bulk two")),
        Step::Key(Key::AltPageUp),
        Step::Custom(|harness| wait_for_top_row(harness, "fixture bulk one")),
        Step::Phase("top"),
        Step::Key(Key::CtrlEnd),
        Step::WaitText {
            text: "reply waiting for release",
            timeout: SETTLE,
        },
        Step::Key(Key::CtrlHome),
        Step::WaitText {
            text: "fixture bulk one line 001",
            timeout: SETTLE,
        },
        Step::Phase("forward"),
        Step::Key(Key::AltPageDown),
        Step::Custom(|harness| wait_for_top_row(harness, "fixture bulk one")),
        Step::Key(Key::AltPageDown),
        Step::Custom(|harness| wait_for_top_row(harness, "fixture bulk two")),
        Step::Phase("reply_grows"),
        Step::Custom(|harness| release_fixture(harness, REPLY_RELEASE)),
        // The chip says so once the reply is in.
        Step::WaitText {
            text: "response ready",
            timeout: STREAM,
        },
        Step::Custom(|harness| wait_for_top_row(harness, "fixture bulk two")),
        Step::Key(Key::AltPageDown),
        Step::WaitText {
            text: "reply completed after release",
            timeout: SETTLE,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);

const COMMANDS: &str = r#"fixture tools call [{"tool":"bash","arguments":{"command":"seq -f 'first %02g' 40"}},{"tool":"bash","arguments":{"command":"seq -f 'second %02g' 40"}}]"#;
/// Holds the turn, then asks with a preselected default.
const HELD_QUESTION: &str = r#"fixture tools call [{"tool":"bash","arguments":{"command":"until [ -e .rho-fixture-release-question ]; do sleep 0.05; done"}},{"tool":"questionnaire","arguments":{"questions":[{"id":"ok","question":"Publish the release now?","type":"confirm","default":true}]}}]"#;
/// The answer as the model gets it, which no form or card shows.
const ANSWERED: &str = "\"source\":\"user\"";
const CLIPBOARD: &[u8] = b"\x1b]52;c;";

/// `text` is on a row that the selection marks.
fn wait_for_mark_on(harness: &mut PtyHarness, text: &str) -> Result<()> {
    harness.wait_for_screen(&format!("{text:?} selected"), SETTLE, |screen| {
        screen
            .rows_text()
            .iter()
            .any(|row| row.starts_with('▌') && row.contains(text))
    })
}

/// `c` copies the whole output, not the rows that show.
fn copy_first_output(harness: &mut PtyHarness) -> Result<()> {
    ensure!(
        harness.raw_sequence_occurrences(CLIPBOARD) == 0,
        "selecting and opening a card wrote the clipboard"
    );
    harness.inject_key(&Key::Char('c'))?;
    // "first 01\nfirst 02\nfirst 03\nfi..." and 40 lines of 9 characters.
    harness.wait_for_raw_sequence_occurrences(
        b"\x1b]52;c;Zmlyc3QgMDEKZmlyc3QgMDIKZmlyc3QgMDMK",
        1,
        SETTLE,
    )?;
    harness.wait_for_raw_sequence_occurrences(b"Zmlyc3QgNDA=", 1, SETTLE)
}

fn assert_not_answered(harness: &mut PtyHarness) -> Result<()> {
    ensure!(
        !harness.screen().contains_text(ANSWERED),
        "a key meant for a card answered the question:\n{}",
        harness.screen().contents()
    );
    Ok(())
}

// Covers: a card that is not the latest opens, copies whole and closes from
// the keyboard with the draft kept; a question that opens meanwhile leaves
// the keyboard on the cards, so the Enter pressed for one never answers it.
// Owner: interactive TUI (PTY).
pub(super) const SELECT_CARDS_SCENARIO: Scenario = Scenario::new(
    "select_cards",
    "Open and copy an earlier card, also as a question opens",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText(COMMANDS),
        Step::Custom(|harness| wait_for_turn_completion_after(harness, "tools calls complete: 2")),
        Step::Phase("open_an_earlier_card"),
        Step::TypeText("kept draft"),
        Step::Key(Key::Alt('o')),
        Step::Custom(|harness| wait_for_mark_on(harness, "second 01")),
        Step::Key(Key::Up),
        Step::Custom(|harness| wait_for_mark_on(harness, "first 01")),
        Step::Key(Key::Enter),
        Step::Custom(|harness| wait_for_mark_on(harness, "first 12")),
        Step::Custom(copy_first_output),
        Step::Key(Key::Enter),
        Step::WaitTextGone {
            text: "first 12",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "> kept draft",
            timeout: SETTLE,
        },
        Step::Phase("background_list_opens"),
        Step::Key(Key::Alt('o')),
        Step::WaitText {
            text: "Esc back",
            timeout: SETTLE,
        },
        Step::Key(Key::Alt('j')),
        Step::WaitText {
            text: "Nothing in the background",
            timeout: SETTLE,
        },
        Step::Key(Key::Char('q')),
        Step::WaitTextGone {
            text: "Nothing in the background",
            timeout: SETTLE,
        },
        Step::AssertText("> kept draft"),
        Step::Key(Key::Ctrl('c')),
        Step::Phase("question_opens"),
        Step::SubmitText(HELD_QUESTION),
        Step::WaitText {
            text: "until [ -e",
            timeout: STREAM,
        },
        Step::Key(Key::Alt('o')),
        // The held command has nothing to open or copy.
        Step::Custom(|harness| wait_for_mark_on(harness, "second 01")),
        Step::Custom(|harness| release_fixture(harness, QUESTION_RELEASE)),
        Step::WaitText {
            text: "Publish the release now?",
            timeout: STREAM,
        },
        Step::Custom(|harness| wait_for_mark_on(harness, "second 01")),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Enter close",
            timeout: SETTLE,
        },
        Step::AssertText("Publish the release now?"),
        Step::Phase("tab_goes_to_the_question"),
        // The caption shows once the question takes keys.
        Step::WaitText {
            text: "Tab answer",
            timeout: SETTLE,
        },
        Step::Key(Key::Tab),
        Step::WaitText {
            text: "Enter submit",
            timeout: SETTLE,
        },
        Step::Custom(assert_not_answered),
        Step::Key(Key::Enter),
        Step::WaitTextGone {
            text: "Enter submit",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
// OSC 52 on every host, instead of the runner's own clipboard.
.with_env(&[("SSH_TTY", "rho-pty-clipboard")]);

// Covers: a subagent's question that opens while no turn runs shows beside
// the cards, and Tab goes to it.
// Owner: interactive TUI (PTY).
pub(super) const IDLE_QUESTION_BESIDE_CARDS_SCENARIO: Scenario = Scenario::new(
    "idle_question_beside_cards",
    "Browse cards as a subagent asks between turns",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("fixture late background questionnaire"),
        Step::Custom(|harness| {
            wait_for_turn_completion_after(
                harness,
                "background questionnaire agent dispatched: agent",
            )
        }),
        Step::Key(Key::Alt('o')),
        Step::WaitText {
            text: "Esc back",
            timeout: SETTLE,
        },
        Step::Custom(super::background_agents::release_child_questionnaire),
        Step::WaitText {
            text: "Choose one color",
            timeout: STREAM,
        },
        Step::AssertText("Esc back"),
        Step::WaitText {
            text: "Tab answer",
            timeout: SETTLE,
        },
        Step::Key(Key::Tab),
        Step::WaitText {
            text: "Enter submit",
            timeout: SETTLE,
        },
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "answered questionnaire for agent",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "background agent questionnaire completion received (delivery 1)",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);
