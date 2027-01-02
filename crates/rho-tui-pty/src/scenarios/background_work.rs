//! `/background`: the session's background work from the keyboard.

use anyhow::Result;

use super::{DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    keys::Key,
    scenario::{Scenario, Step},
    PtyHarness,
};

/// Starts two services alike, so either may be listed first. Their output
/// differs from their command, so only the output view shows it. Both start
/// before the stop, whose result starts a turn that a later prompt would join.
const START_SERVICES: Step = Step::SubmitText(
    r#"fixture tools call [{"tool":"process","arguments":{"action":"start","kind":"service","command":"echo ready-$((40+2)); sleep 600"}},{"tool":"process","arguments":{"action":"start","kind":"service","command":"echo ready-$((40+2)); sleep 600"}}]"#,
);

fn wait_for_selected(harness: &mut PtyHarness, state: &str) -> Result<()> {
    harness.wait_for_text(&format!("→ {state}"), SETTLE)
}

// Covers: with a turn running and no mouse, the key opens the list, Enter a
// process's output and Esc the list again, and a stop needs Enter to end the
// process, which stays listed as stopped; quitting while one runs says so.
// Owner: interactive TUI
pub(super) const BACKGROUND_WORK_SCENARIO: Scenario = Scenario::new(
    "background_work",
    "List, read, and stop background work from the keyboard during a turn",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("start_services"),
        START_SERVICES,
        Step::WaitText {
            text: "tools calls complete: 2",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        Step::WaitText {
            text: "2 processes running",
            timeout: STREAM,
        },
        Step::Phase("open_during_turn"),
        Step::SubmitText("fixture delay"),
        Step::WaitText {
            text: "partial assistant before cancellation",
            timeout: STREAM,
        },
        Step::SubmitText("/background"),
        Step::Custom(|harness| wait_for_selected(harness, "running")),
        Step::Phase("read_output"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "ready-42",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::Custom(|harness| wait_for_selected(harness, "running")),
        Step::Phase("cancel_stop"),
        Step::Key(Key::Char('s')),
        Step::WaitText {
            text: "Enter stop",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "s stop",
            timeout: SETTLE,
        },
        Step::AssertText("→ running"),
        Step::Phase("stop"),
        Step::Key(Key::Char('s')),
        Step::WaitText {
            text: "Enter stop",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::Custom(|harness| wait_for_selected(harness, "stopped")),
        Step::Phase("quit_with_one_running"),
        Step::Key(Key::Alt('j')),
        Step::WaitTextGone {
            text: "→ stopped",
            timeout: SETTLE,
        },
        super::STOP_TURN,
        super::TURN_IDLE,
        Step::ExitCommand,
        Step::AssertText("1 process still running"),
    ],
    /*smoke*/ false,
);
