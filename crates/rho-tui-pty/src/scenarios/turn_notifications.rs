//! An unfocused terminal gets an OSC 9 notification, naming the session, when
//! an approval opens and again when the turn finishes or fails.

use anyhow::Result;

use crate::{
    env::IsolatedHome,
    harness::{PtyHarness, WaitTimeout},
    scenario::{Scenario, Step},
};

use super::{DEFAULT_SIZE, STARTUP};

const STREAM: WaitTimeout = WaitTimeout::secs(20, "stream response");
const FOCUS_LOST: &[u8] = b"\x1b[O";
const APPROVAL: &str = "waiting for approval";
const FINISHED: &str = "turn finished";
const FAILED: &str = "turn failed";

/// The notification that says `message` of the fixture's titled session.
fn notification(message: &str) -> Vec<u8> {
    format!("\x1b]9;rho: {message} · Fixture session title\x07").into_bytes()
}

// Covers: focus reporting gates notifications, an approval notifies at once,
// a turn notifies as it ended when the TUI returns to idle, and one the user
// stopped does not; each names the session.
// Owner: interactive TUI event loop (notifier wiring), not the pure notifier.
pub(super) const TURN_NOTIFICATIONS_SCENARIO: Scenario = Scenario::new(
    "turn_notifications",
    "Notify an unfocused terminal when an approval opens and when the turn finishes or fails",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        // Titled first, so every notification below names it by its title.
        Step::SubmitText("hello"),
        Step::WaitText {
            text: "session titled:",
            timeout: STREAM,
        },
        Step::Custom(lose_focus),
        Step::SubmitText("fixture approval long"),
        Step::Phase("approval_notifies"),
        Step::Custom(wait_for_approval_notification),
        Step::Phase("finished_turn_notifies"),
        Step::Custom(deny_and_wait_for_finished_notification),
        Step::Phase("failed_turn_notifies"),
        Step::SubmitText("fixture stream failure"),
        Step::Custom(wait_for_failed_notification),
        Step::Phase("stopped_turn_is_silent"),
        Step::SubmitText("fixture delay"),
        Step::WaitText {
            text: "partial assistant before cancellation",
            timeout: STREAM,
        },
        Step::Key(crate::keys::Key::Esc),
        Step::WaitText {
            text: "model interrupted",
            timeout: STREAM,
        },
        // This turn's notification comes after any the stopped one sent.
        Step::SubmitText("again"),
        Step::Custom(wait_for_only_the_next_turn),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
// Ghostty speaks OSC 9; without a known terminal Rho falls back to BEL, which
// the raw stream cannot tell apart from OSC terminators.
.with_env(&[("TERM_PROGRAM", "ghostty")])
.with_setup(setup_supervised);

fn setup_supervised(home: &IsolatedHome) -> Result<()> {
    let config = std::fs::read_to_string(&home.config_path)?;
    std::fs::write(
        &home.config_path,
        config.replacen(
            "permission_mode = \"bypass\"\n",
            "permission_mode = \"supervised\"\n",
            1,
        ),
    )?;
    Ok(())
}

fn lose_focus(harness: &mut PtyHarness) -> Result<()> {
    harness.inject_bytes(FOCUS_LOST)
}

fn wait_for_approval_notification(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_text("Allow for session", STREAM)?;
    harness.wait_for_raw_sequence_occurrences(&notification(APPROVAL), 1, STREAM)
}

fn deny_and_wait_for_finished_notification(harness: &mut PtyHarness) -> Result<()> {
    // The key hints show once the prompt takes keys.
    harness.wait_for_text("Enter confirm", STREAM)?;
    // Deny is the default choice; Enter resolves it and the turn continues.
    harness.inject_key(&crate::keys::Key::Enter)?;
    harness.wait_for_raw_sequence_occurrences(&notification(FINISHED), 1, STREAM)?;
    let approvals = harness.raw_sequence_occurrences(&notification(APPROVAL));
    anyhow::ensure!(approvals == 1, "approval notified {approvals} times");
    Ok(())
}

fn wait_for_failed_notification(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_raw_sequence_occurrences(&notification(FAILED), 1, STREAM)
}

fn wait_for_only_the_next_turn(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_text("fixture response: again", STREAM)?;
    harness.wait_for_raw_sequence_occurrences(&notification(FINISHED), 2, STREAM)?;
    // Whatever they say, for the approval and the three turns not stopped.
    let sent = harness.raw_sequence_occurrences(b"\x1b]9;");
    anyhow::ensure!(sent == 4, "sent {sent} notifications, not 4");
    Ok(())
}
