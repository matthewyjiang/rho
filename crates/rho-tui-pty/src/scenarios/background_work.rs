//! `/background`: the session's background work from the keyboard.

use anyhow::Result;

use super::{DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    keys::Key,
    scenario::{Scenario, Step},
    PtyHarness,
};

/// Starts a service whose output differs from its command, so only the
/// output view shows it.
const START_SERVICE: Step = Step::SubmitText(
    r#"fixture tools call [{"tool":"process","arguments":{"action":"start","kind":"service","command":"echo ready-$((40+2)); sleep 600"}}]"#,
);
const SERVICE_ON_RAIL: Step = Step::WaitText {
    text: "└ ⚙ echo ready",
    timeout: STREAM,
};

fn wait_for_selected(harness: &mut PtyHarness, state: &str) -> Result<()> {
    harness.wait_for_text(&format!("→ {state}"), SETTLE)
}

/// Waits for the list to show a running process: the exit line counts what
/// the list shows, while the rail may still show only the stopped one.
fn wait_for_running_process(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("a running process in the list", STREAM, |screen| {
        screen
            .rows_text()
            .iter()
            // A list row starts, inside the panel's border, with its state;
            // the rail's rows say "running" after the command.
            .flat_map(|row| row.split('│').skip(1))
            .any(|cell| cell.trim_start_matches([' ', '→']).starts_with("running"))
    })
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
        Step::Phase("start_service"),
        START_SERVICE,
        Step::WaitText {
            text: "Worked for",
            timeout: STREAM,
        },
        SERVICE_ON_RAIL,
        Step::Phase("open_during_turn"),
        Step::SubmitText("fixture delay"),
        Step::WaitText {
            text: "partial assistant before cancellation",
            timeout: STREAM,
        },
        Step::Key(Key::Alt('j')),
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
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "→ stopped",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        super::TURN_IDLE,
        START_SERVICE,
        Step::Key(Key::Alt('j')),
        Step::Custom(wait_for_running_process),
        Step::Key(Key::Alt('j')),
        Step::WaitTextGone {
            text: "Esc close",
            timeout: SETTLE,
        },
        super::TURN_IDLE,
        Step::ExitCommand,
        Step::AssertText("1 process still running"),
    ],
    /*smoke*/ false,
);
