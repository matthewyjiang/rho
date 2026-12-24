//! A question a started session asks the session that started it is that
//! session's first, and the user's once that session's turn ends without
//! answering it.

use anyhow::Result;

use super::{DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    keys::Key,
    scenario::{Scenario, Step},
    PtyHarness,
};

const FOCUS_LOST: &[u8] = b"\x1b[O";
const ASKED_THE_USER: &[u8] =
    b"\x1b]9;rho: waiting for your answers \xc2\xb7 Fixture session title\x07";
/// What the fixture model replies to the turn that delivers the notice.
const WOKEN_REPLY: &str = "sessions notification seen";
/// The title the fixture gives the session the turn starts.
const STARTED_TITLE: &str = "Fixture session title";

/// The rail row of the started session, if any: the transcript names it
/// too, but only the rail hangs it from a branch.
fn started_row(rows: &[String]) -> Option<usize> {
    rows.iter().position(|line| {
        ["└ ◉ ", "├ ◉ ", "└ ", "├ "]
            .iter()
            .any(|branch| line.contains(&format!("{branch}{STARTED_TITLE}")))
    })
}

fn lose_focus(harness: &mut PtyHarness) -> Result<()> {
    harness.inject_bytes(FOCUS_LOST)
}

/// Waits until the turn the daemon woke this session for has ended, as
/// its closing `Worked for` line below its reply says, and the started
/// session's rail row needs input. Following a session waits for no turn
/// here: one still running refuses it.
fn wait_for_needs_input_row(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen(
        "the woken turn ended, giving the question back",
        STREAM,
        |screen| {
            let rows = screen.rows_text();
            let reply = rows.iter().rposition(|line| line.contains(WOKEN_REPLY));
            let ended = rows.iter().rposition(|line| line.contains("Worked for"));
            let turn_over = reply.zip(ended).is_some_and(|(reply, ended)| ended > reply);
            turn_over && started_row(&rows).is_some_and(|row| rows[row].contains("needs input"))
        },
    )
}

/// Followed, its question's form shows, and the unfocused terminal is told
/// the user is asked. Only the form names the question's choice; the
/// notice in this session's transcript names the form's title.
fn wait_for_users_question(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_text("Choose one color", STREAM)?;
    harness.wait_for_raw_sequence_occurrences(ASKED_THE_USER, 1, STREAM)
}

// Covers: the followed session is woken with a question a session it
// started asks, told it goes to the user unless it answers this turn (it
// reports to no session, so the question goes no higher); once
// that turn ends unanswered the started session's rail row needs input, and
// following it asks the user, notifying an unfocused terminal.
// Owner: daemon wake for started sessions, as the TUI shows it.
pub(super) const STARTED_SESSION_QUESTION_GOES_TO_USER_SCENARIO: Scenario = Scenario::new(
    "started_session_question_goes_to_user",
    "Give the user a started session's question its parent left unanswered",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Custom(lose_focus),
        Step::Phase("start_session"),
        Step::SubmitText(
            r#"fixture sessions call [{"action":"new","workspace":"$WORKSPACE","prompt":"fixture questionnaire"}]"#,
        ),
        // The notice can scroll the call's own result off the screen at
        // once, so only the notice is waited for.
        Step::Phase("parent_told"),
        Step::WaitText {
            text: "else to the user",
            timeout: STREAM,
        },
        Step::Phase("returned_to_the_user"),
        Step::Custom(wait_for_needs_input_row),
        // Through `/attach`, whose list does not move as the turn that read
        // the notice ends, as the rail can.
        Step::Phase("follow_it"),
        Step::SubmitText("/attach"),
        Step::WaitText {
            text: "attaching follows it",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::Custom(wait_for_users_question),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
// Ghostty speaks OSC 9, so a notification is a sequence the raw stream holds.
.with_env(&[("TERM_PROGRAM", "ghostty")]);
