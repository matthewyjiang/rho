//! A request that opens while the person writes a message: the draft stays,
//! the keyboard with it, and Tab goes to the request and back.

use anyhow::{ensure, Result};

use super::{release_fixture, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
    PtyHarness,
};

/// What the gated command below waits for.
const RELEASE: &str = ".rho-fixture-release-request";
/// Holds the turn until [`RELEASE`], then asks with a preselected default.
const HELD_QUESTION: &str = r#"fixture tools call [{"tool":"bash","arguments":{"command":"until [ -e .rho-fixture-release-request ]; do sleep 0.05; done"}},{"tool":"questionnaire","arguments":{"questions":[{"id":"ok","question":"Publish the release now?","type":"confirm","default":true}]}}]"#;
/// The answer as the model gets it, which no form or card shows.
const ANSWERED: &str = "\"source\":\"user\"";

fn release_request(harness: &mut PtyHarness) -> Result<()> {
    release_fixture(harness, RELEASE)
}

/// Both are on screen, the draft under the request.
fn wait_for_draft_under_question(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("the question above the draft", SETTLE, |screen| {
        let rows = screen.rows_text();
        let row = |text: &str| rows.iter().rposition(|row| row.contains(text));
        let question = row("▸ Publish the release now?");
        question.is_some() && row("○ No").is_some() && question < row("hold the release")
    })
}

fn assert_not_answered(harness: &mut PtyHarness) -> Result<()> {
    ensure!(
        !harness.screen().contains_text(ANSWERED),
        "a key meant for the message answered the question:\n{}",
        harness.screen().contents()
    );
    Ok(())
}

// Covers: a question that opens over a draft leaves it, its cursor and its
// undo; typing goes on in it, and its Enter sends it rather than the form's
// default; Tab goes to the form and back, at 80 and at 60 columns.
// Owner: interactive TUI (PTY).
pub(super) const REQUEST_KEEPS_DRAFT_SCENARIO: Scenario = Scenario::new(
    "request_keeps_draft",
    "Keep writing while a question opens, then answer it and find the draft again",
    PtySize { rows: 24, cols: 80 },
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText(HELD_QUESTION),
        Step::WaitText {
            text: "until [ -e",
            timeout: STREAM,
        },
        Step::Phase("question_opens_over_a_draft"),
        Step::TypeText("hold the relese"),
        Step::Key(Key::Left),
        Step::Key(Key::Left),
        Step::WaitText {
            text: "hold the relese",
            timeout: SETTLE,
        },
        Step::Custom(release_request),
        Step::WaitText {
            text: "Tab answer",
            timeout: STREAM,
        },
        Step::TypeText("a"),
        Step::Custom(wait_for_draft_under_question),
        Step::Resize { rows: 24, cols: 60 },
        Step::Custom(wait_for_draft_under_question),
        Step::Phase("enter_sends_the_message"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "STEER",
            timeout: SETTLE,
        },
        Step::WaitText {
            text: "Tab answer",
            timeout: SETTLE,
        },
        Step::Custom(assert_not_answered),
        Step::Phase("tab_goes_there_and_back"),
        Step::TypeText("next draft"),
        Step::Key(Key::Tab),
        Step::WaitText {
            text: "Tab message",
            timeout: SETTLE,
        },
        Step::Key(Key::Down),
        Step::WaitText {
            text: "→ ● No",
            timeout: SETTLE,
        },
        Step::Key(Key::Tab),
        Step::WaitText {
            text: "Tab answer",
            timeout: SETTLE,
        },
        Step::TypeText(" here"),
        Step::WaitText {
            text: "next draft here",
            timeout: SETTLE,
        },
        Step::Key(Key::Tab),
        Step::WaitText {
            text: "Enter submit",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitTextGone {
            text: "Tab message",
            timeout: STREAM,
        },
        Step::Phase("draft_is_back_with_its_undo"),
        Step::WaitText {
            text: "next draft here",
            timeout: STREAM,
        },
        Step::Key(Key::Ctrl('z')),
        Step::WaitTextGone {
            text: "next draft here",
            timeout: SETTLE,
        },
        Step::AssertText("next draft"),
        Step::Key(Key::Ctrl('c')),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);

// Covers: a message whose first word is a path or no command at all is sent
// as typed, as it is from any other client; a mistyped command says which
// one was meant and leaves the message as it was.
// Owner: interactive TUI (PTY).
pub(super) const SLASH_WORD_SCENARIO: Scenario = Scenario::new(
    "slash_word_message",
    "Send messages that start with a path, and correct a mistyped command",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("/etc/hosts has a bad line"),
        Step::WaitText {
            text: "fixture response: /etc/hosts has a bad line",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        Step::SubmitText("/tmp is full"),
        Step::WaitText {
            text: "fixture response: /tmp is full",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        Step::Phase("mistyped"),
        Step::SubmitText("/hepl"),
        Step::WaitText {
            text: "did you mean /help?",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "> /hepl",
            timeout: SETTLE,
        },
        Step::Key(Key::Ctrl('c')),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);
