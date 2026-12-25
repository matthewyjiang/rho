//! The suggested next message in the empty message box.

use std::{fs::OpenOptions, io::Write};

use anyhow::{ensure, Result};

use super::{
    assert_helpers::{wait_for_composer, wait_for_turn_completion_after},
    SETTLE, STARTUP, STREAM,
};
use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
};

/// Longer than the box is wide, so it is cut until `Tab`.
const ASK: &str = "fixture suggestion add tests for the three cases above, then commit and push";
const SENT: &str = "fixture response: add tests";

// Covers: after a turn the empty message box shows the suggestion on one
// row; Enter does not send it, typing hides it and emptying the box brings it
// back; Tab types all of it and sends nothing, and only Enter after that
// does, which ends the suggestion.
// Owner: interactive TUI (PTY).
pub(super) const SCENARIO: Scenario = Scenario::new(
    "suggested_next_message",
    "Take the suggested next message with Tab, then send it",
    PtySize { rows: 24, cols: 60 },
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText(ASK),
        Step::Phase("suggested"),
        Step::Custom(wait_for_suggestion),
        Step::Key(Key::Enter),
        Step::Phase("typing_hides_it"),
        Step::TypeText("x"),
        Step::Custom(typed_text_alone),
        Step::Key(Key::Backspace),
        Step::Custom(wait_for_suggestion),
        Step::Phase("tab_types_it"),
        Step::Key(Key::Tab),
        Step::Custom(whole_and_unsent),
        Step::Phase("enter_sends_it"),
        Step::Key(Key::Enter),
        Step::Custom(sent_and_gone),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(suggest_next_message);

fn suggest_next_message(home: &IsolatedHome) -> Result<()> {
    // The file ends in its `[behavior]` table.
    writeln!(
        OpenOptions::new().append(true).open(&home.config_path)?,
        "suggest_next_message = true"
    )?;
    Ok(())
}

fn wait_for_suggestion(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("the suggestion on one row", STREAM, |screen| {
        let rows = screen.rows_text();
        let row = usize::from(screen.cursor().0);
        let shown = rows.get(row).is_some_and(|text| {
            let text = text.trim();
            text.starts_with("> add tests for the three cases") && text.ends_with("…  Tab")
        });
        shown && rows.get(row + 1).is_some_and(|text| text.contains("──"))
    })
}

fn typed_text_alone(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("only the typed letter", SETTLE, |screen| {
        let row = usize::from(screen.cursor().0);
        screen
            .rows_text()
            .get(row)
            .is_some_and(|text| text.trim() == "> x")
    })
}

fn whole_and_unsent(harness: &mut PtyHarness) -> Result<()> {
    wait_for_composer(harness, "and push")?;
    ensure!(
        !harness.screen().contains_text(SENT),
        "the suggestion was sent before Enter on it:\n{}",
        harness.screen().contents()
    );
    Ok(())
}

fn sent_and_gone(harness: &mut PtyHarness) -> Result<()> {
    wait_for_turn_completion_after(harness, SENT)?;
    wait_for_composer(harness, "Type a message")
}
