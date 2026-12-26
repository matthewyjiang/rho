//! Live background-process rows in the activity rail.

use anyhow::Result;

use super::SETTLE;
use super::{assert_helpers::assert_cancelled_rail_click, DEFAULT_SIZE, STARTUP, STREAM};
use crate::screen::ScreenModel;
use crate::{
    harness::WaitTimeout,
    keys::{Key, MouseButton},
    scenario::{Scenario, Step},
    PtyHarness,
};

pub(super) const PROCESS_RAIL_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("spawn_background_process"),
    Step::SubmitText("fixture process rail"),
    Step::WaitText {
        text: "process rail fixture dispatched",
        timeout: STREAM,
    },
    Step::Phase("rail_survives_turn_end"),
    Step::WaitText {
        text: "└ ⚙ sleep 60",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

fn active_process_row(harness: &mut PtyHarness) -> Result<u16> {
    // Prefer the rail glyph. The finished process card also shows
    // `└ sleep 60`, and hovering that row is not the peek target.
    let row_of = |screen: &ScreenModel| {
        screen
            .rows_text()
            .iter()
            .position(|line| line.contains("⚙ sleep 60"))
    };
    harness.wait_for_screen("active process row", SETTLE, |screen| {
        row_of(screen).is_some()
    })?;
    Ok(row_of(harness.screen()).expect("waited for the row") as u16 + 1)
}

fn assert_process_rail_peek_flow(harness: &mut PtyHarness) -> Result<()> {
    let column = 3;
    let row = active_process_row(harness)?;
    harness.mouse_move(column, row)?;
    harness.wait_for_text("peek", WaitTimeout::secs(10, "process hover action hint"))?;

    assert_cancelled_rail_click(harness, column, row, "peek")?;

    let row = active_process_row(harness)?;
    harness.mouse(MouseButton::Left, column, row, true)?;
    harness.mouse(MouseButton::Left, column, row, false)?;
    harness.wait_for_text(
        "Esc back",
        WaitTimeout::secs(10, "process click release peek"),
    )?;
    if !harness.screen().contains_text("sleep 60") {
        anyhow::bail!(
            "peek header missing command:\n{}",
            harness.screen().debug_dump()
        );
    }
    harness.inject_key(&Key::Char('q'))?;
    harness.wait_for_text(
        "└ ⚙ sleep 60",
        WaitTimeout::secs(10, "peek q returns to composer"),
    )?;
    Ok(())
}

pub(super) const PROCESS_RAIL_PEEK_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("spawn_background_process"),
    Step::SubmitText("fixture process rail"),
    Step::WaitText {
        text: "process rail fixture dispatched",
        timeout: STREAM,
    },
    Step::Phase("hover_drag_and_click_peek"),
    Step::WaitText {
        text: "└ ⚙ sleep 60",
        timeout: STREAM,
    },
    Step::Custom(assert_process_rail_peek_flow),
    Step::ExitCommand,
];

/// Queued input must render *below* live activity rows.
///
/// A follow-up is queued while a background process is still live, so the
/// process rail and the pending-input panel are on screen together. Asserting
/// their row order is what fails if pending input ever moves back above active
/// work: with the pre-fix layout the pending row sat above the process row.
fn assert_pending_input_below_process_row(harness: &mut PtyHarness) -> Result<()> {
    // The queued follow-up has a row in the pending-input panel.
    let rows_of = |screen: &ScreenModel| {
        let rows = screen.rows_text();
        let process_row = rows.iter().position(|line| line.contains("⚙ sleep 60"));
        let pending_row = rows
            .iter()
            .position(|line| line.contains("1  queued follow up"));
        (process_row, pending_row)
    };
    harness.wait_for_screen("live process row and queued follow-up", SETTLE, |screen| {
        matches!(rows_of(screen), (Some(_), Some(_)))
    })?;
    let (Some(process_row), Some(pending_row)) = rows_of(harness.screen()) else {
        unreachable!("waited for both rows");
    };
    anyhow::ensure!(
        process_row < pending_row,
        "pending input (row {pending_row}) must render below the live process row \
         (row {process_row}):\n{}",
        harness.screen().debug_dump()
    );
    Ok(())
}

/// `sleep 60` outlives the turn that started it, so the second turn has a live
/// process row on screen while a follow-up is queued into it.
pub(super) const PENDING_INPUT_BELOW_ACTIVITY_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("spawn_background_process"),
    Step::SubmitText("fixture process rail"),
    Step::WaitText {
        text: "process rail fixture dispatched",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "└ ⚙ sleep 60",
        timeout: STREAM,
    },
    Step::Phase("start_second_turn"),
    Step::SubmitText("fixture delay"),
    Step::WaitText {
        text: "partial assistant before cancellation",
        timeout: STREAM,
    },
    Step::Phase("queue_follow_up_while_process_live"),
    Step::TypeText("queued follow up"),
    Step::Key(Key::AltEnter),
    Step::WaitText {
        text: "1  queued follow up",
        timeout: STREAM,
    },
    Step::Custom(assert_pending_input_below_process_row),
    Step::CtrlCExit,
];

pub(super) const PENDING_INPUT_BELOW_ACTIVITY_SCENARIO: Scenario = Scenario::new(
    "pending_input_below_activity",
    "Queue a follow-up while a process is live and keep pending input below the rail",
    DEFAULT_SIZE,
    PENDING_INPUT_BELOW_ACTIVITY_STEPS,
    /*smoke*/ true,
);

pub(super) const PROCESS_RAIL_SCENARIO: Scenario = Scenario::new(
    "process_rail",
    "Show a live background process in the activity rail after the turn ends",
    DEFAULT_SIZE,
    PROCESS_RAIL_STEPS,
    /*smoke*/ false,
);

fn end_service(harness: &mut PtyHarness) -> Result<()> {
    super::release_fixture(harness, ".rho-fixture-end-service")
}

/// Waits until the ended service's row is under a blank line: nothing runs,
/// so nothing spins. Its result wakes no turn, so the row stays.
fn wait_for_still_finished_row(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("a finished row under no spinner", STREAM, |screen| {
        let rows = screen.rows_text();
        rows.iter()
            .position(|line| line.contains("└ ⚙ until") && line.contains("✓ exit 0"))
            .and_then(|row| row.checked_sub(1))
            .is_some_and(|above| rows[above].trim().is_empty())
    })
}

// Covers: once a service ended and nothing runs, the activity line does not
// spin over its finished row.
// Owner: activity rail.
pub(super) const ENDED_SERVICE_RAIL_SCENARIO: Scenario = Scenario::new(
    "ended_service_rail",
    "Stop the spinner once a service process ended and nothing runs",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("start_service"),
        Step::SubmitText(
            r#"fixture tools call [{"tool":"process","arguments":{"action":"start","kind":"service","command":"until [ -e .rho-fixture-end-service ]; do sleep 0.05; done"}}]"#,
        ),
        Step::WaitText {
            text: "tools calls complete: 1",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        // Ended within the turn, its result would reach the model there.
        Step::Phase("service_ends_between_turns"),
        Step::Custom(end_service),
        Step::Custom(wait_for_still_finished_row),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);

pub(super) const PROCESS_RAIL_PEEK_SCENARIO: Scenario = Scenario::new(
    "process_rail_peek",
    "Hover a process row, then click to open and leave the read-only peek view",
    DEFAULT_SIZE,
    PROCESS_RAIL_PEEK_STEPS,
    /*smoke*/ false,
);
