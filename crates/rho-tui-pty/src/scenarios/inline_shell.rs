//! Inline shell commands, idle and while a model turn is active. A FIFO holds
//! each cancelled command and a release marker holds the turn, so neither ends
//! before the scenario says so.

use anyhow::{Context, Result};

use super::{fifo, fixture_release::release_fixture, DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    keys::Key,
    scenario::{Scenario, Step},
    PtyHarness,
};

const GATE: &str = "gate";

/// The empty composer's hint while a turn runs and no inline shell does.
const ONLY_TURN_RUNS: Step = Step::WaitText {
    text: "Esc twice to stop",
    timeout: STREAM,
};

// Covers: Esc cancels a running inline shell, idle or during a model turn,
// where it leaves the turn running, and during a turn `!!` and `!` commands run to their end,
// a person's and no session's.
// Owner: interactive UX (PTY)
pub(super) const INLINE_SHELL_DURING_TURN_SCENARIO: Scenario = Scenario::new(
    "inline_shell_during_turn",
    "Cancel and run inline shell commands during an active turn",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("cancel_idle_shell"),
        // `%s` keeps each command's text from matching its output.
        Step::SubmitText("!!printf 'idle-%s' started; cat gate"),
        Step::WaitText {
            text: "idle-started",
            timeout: STREAM,
        },
        Step::Custom(cancel_held_shell),
        Step::Phase("hold_turn"),
        Step::SubmitText("fixture gated reply"),
        Step::WaitText {
            text: "reply waiting for release",
            timeout: STREAM,
        },
        ONLY_TURN_RUNS,
        Step::Phase("cancel_shell_during_turn"),
        Step::SubmitText("!!printf 'held-%s' started; cat gate"),
        Step::WaitText {
            text: "held-started",
            timeout: STREAM,
        },
        Step::Custom(cancel_held_shell),
        ONLY_TURN_RUNS,
        Step::Phase("local_shell"),
        Step::SubmitText("!!printf 'local-%s' ran"),
        Step::WaitText {
            text: "local-ran",
            timeout: STREAM,
        },
        ONLY_TURN_RUNS,
        Step::Phase("context_shell"),
        Step::SubmitText("!printf 'context-%s' \"${RHO_SESSION_ID-person}\""),
        Step::WaitText {
            text: "context-person",
            timeout: STREAM,
        },
        ONLY_TURN_RUNS,
        Step::Phase("finish_turn"),
        Step::Custom(|harness| release_fixture(harness, ".rho-fixture-release-reply")),
        Step::WaitText {
            text: "reply completed after release",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(create_gate);

fn create_gate(home: &IsolatedHome) -> Result<()> {
    fifo::create(&home.workspace.join(GATE))
}

/// Cancels the shell whose command reads the gate. The gate stays open and
/// unwritten, so only the cancel can end that command.
fn cancel_held_shell(harness: &mut PtyHarness) -> Result<()> {
    let gate = harness
        .working_directory()
        .context("pty harness has no working directory")?
        .join(GATE);
    let _writer = fifo::open_writer(harness, &gate)?;
    harness.inject_key(&Key::Esc)?;
    fifo::wait_for_reader_exit(harness, &gate)
}
