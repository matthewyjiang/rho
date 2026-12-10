//! Tool-card hover lift and click-to-expand pointer behavior.

use anyhow::Result;

use super::SETTLE;
use super::{STARTUP, STREAM};
use crate::screen::ScreenModel;
use crate::{
    harness::WaitTimeout, keys::MouseButton, scenario::Step, screen::CellColor, PtyHarness,
};

/// The rendered look of every text cell in `row`: bold flag plus ink color.
/// The hover lift changes one of the two without changing the text itself.
fn row_look(screen: &ScreenModel, row: u16) -> Vec<(bool, CellColor)> {
    (0..screen.cols())
        .filter_map(|col| {
            let cell = screen.cell(row, col)?;
            (!cell.contents.trim().is_empty()).then_some((cell.bold, cell.fg))
        })
        .collect()
}

/// Poll until `want` holds on `row`, failing with `what` and a dump.
fn wait_for_row_look(
    harness: &mut PtyHarness,
    row: u16,
    want: &dyn Fn(&(bool, CellColor)) -> bool,
    what: &str,
) -> Result<()> {
    harness.wait_for_screen(what, SETTLE, |screen| {
        let look = row_look(screen, row);
        !look.is_empty() && look.iter().all(want)
    })
}

/// Screen row containing `needle`, polling until it renders.
fn row_containing(harness: &mut PtyHarness, needle: &str) -> Result<u16> {
    let row_of = |screen: &ScreenModel| {
        screen
            .rows_text()
            .iter()
            .position(|line| line.contains(needle))
    };
    harness.wait_for_screen(&format!("row with {needle:?}"), SETTLE, |screen| {
        row_of(screen).is_some()
    })?;
    Ok(row_of(harness.screen()).expect("waited for the row") as u16)
}

/// Last line of the 40-line hover fixture; hidden while the card is collapsed.
const EXPANDED_ONLY_LINE: &str = "hover fixture line 40";

fn prompt_row(harness: &mut PtyHarness) -> Result<u16> {
    row_containing(harness, "more lines")
}

// Covers: hovering a collapsed tool card lifts its text ink on pointer entry
// and reverts on pointer exit; a completed click still expands the card and
// the lift survives the click without any pointer motion.
// Owner: interactive UX (PTY).
fn assert_hover_lift_and_click_expand(harness: &mut PtyHarness) -> Result<()> {
    let row = prompt_row(harness)?;
    let baseline = row_look(harness.screen(), row);
    assert!(
        !baseline.is_empty(),
        "tool card prompt row has no text cells:\n{}",
        harness.screen().debug_dump()
    );

    // SGR mouse coordinates are 1-based.
    let column = 6u16;
    let sgr_row = row + 1;
    let unlifted = baseline
        .first()
        .copied()
        .unwrap_or((false, CellColor::Default));
    let lifted_from_baseline = |look: &(bool, CellColor)| *look != unlifted;
    harness.mouse_move(column, sgr_row)?;
    wait_for_row_look(
        harness,
        row,
        &lifted_from_baseline,
        "hover did not lift the tool card prompt row",
    )?;

    harness.mouse_move(column, 1)?;
    // A late session-title notice can insert a history row and shift the
    // card; re-resolve so we do not sample a different line as "unlifted".
    let row = prompt_row(harness)?;
    wait_for_row_look(
        harness,
        row,
        &|look| *look == unlifted,
        "hover lift did not revert after the pointer left the card",
    )?;

    // Wheel scrolling shifts content under the stationary pointer; the lift
    // must re-anchor from the frame layout, not only from mouse moves.
    let sgr_row = row + 1;
    harness.mouse_move(column, sgr_row)?;
    let before_wheel = harness.screen().contents();
    for _ in 0..4 {
        harness.mouse(MouseButton::WheelUp, column, sgr_row, true)?;
    }
    harness.wait_for_screen("wheel up scrolled the transcript", SETTLE, |screen| {
        screen.contents() != before_wheel
    })?;
    for _ in 0..4 {
        harness.mouse(MouseButton::WheelDown, column, sgr_row, true)?;
    }
    wait_for_row_look(
        harness,
        row,
        &lifted_from_baseline,
        "scrolling away and back did not restore the hover lift",
    )?;

    harness.mouse(MouseButton::Left, column, sgr_row, true)?;
    harness.mouse(MouseButton::Left, column, sgr_row, false)?;
    // Only the expanded card paints its last body line.
    harness.wait_for_text(
        EXPANDED_ONLY_LINE,
        WaitTimeout::secs(10, "click expanded the tool card"),
    )?;

    // The lift must survive the click with no pointer motion. The expanded
    // card fills most of the viewport, so track its last body row and
    // leave the card for the statusline row below the history area. Capture
    // the lifted look while the pointer still rests on the card, then require
    // the away-move to change it; if the click had dropped the lift, there
    // would be nothing left to change.
    let body_row_after_click = row_containing(harness, EXPANDED_ONLY_LINE)?;
    let lifted = row_look(harness.screen(), body_row_after_click);
    let lifted_first = lifted
        .first()
        .copied()
        .unwrap_or((false, CellColor::Default));
    let statusline_row = harness.screen().rows() - 1;
    harness.mouse_move(column, statusline_row + 1)?;
    wait_for_row_look(
        harness,
        body_row_after_click,
        &|look| *look != lifted_first,
        "click toggle dropped the hover lift until the pointer moved",
    )?;
    Ok(())
}

pub(super) const TOOL_CARD_HOVER_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("hover_lift_and_click_expand"),
    Step::SubmitText("fixture hover tool"),
    Step::WaitText {
        text: "more lines",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "hover tool lifecycle complete",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "session titled:",
        timeout: STREAM,
    },
    Step::Custom(assert_hover_lift_and_click_expand),
    Step::ExitCommand,
];
