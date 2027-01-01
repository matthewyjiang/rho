//! Supervised permission-mode switch and bounded process approval.

use anyhow::Result;

use crate::{
    harness::{PtyHarness, WaitTimeout},
    keys::Key,
    scenario::Step,
};

use super::{SETTLE, STARTUP};

const STREAM: WaitTimeout = WaitTimeout::secs(20, "stream response");

pub(super) const SUPERVISED_APPROVAL_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("enable_supervised_mode"),
    Step::SubmitText("/permissions supervised"),
    // Mode changes are routine status text without a toast; the statusline
    // segment is the observable signal.
    Step::WaitText {
        text: "Supervised ·",
        timeout: SETTLE,
    },
    Step::Phase("inspect_long_process_approval"),
    Step::SubmitText("fixture approval long"),
    Step::WaitText {
        text: "bash wants to run a command",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "reviewing harmless fixture",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "Allow for session",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "→ Deny",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "PgUp/PgDn details",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "↓ later",
        timeout: SETTLE,
    },
    // Page size depends on terminal chrome; scroll until the suffix is visible
    // instead of hard-coding a PageDown count.
    Step::Custom(scroll_approval_detail_until_suffix_visible),
    Step::WaitText {
        text: "↑ earlier",
        timeout: SETTLE,
    },
    Step::Key(Key::PageUp),
    Step::WaitText {
        text: "reviewing harmless fixture",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    // Esc answers nothing: the approval waits above the message box, where
    // Esc twice stops the turn as it does without an approval.
    Step::WaitText {
        text: "Esc twice to stop",
        timeout: SETTLE,
    },
    Step::AssertText("→ Deny"),
    Step::Key(Key::Tab),
    // The message box stays below, so this short screen has no row for the
    // approval's own key hints.
    Step::WaitText {
        text: "Tab message",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Esc twice to stop",
        timeout: SETTLE,
    },
    super::STOP_TURN,
    Step::WaitText {
        text: "model interrupted",
        timeout: STREAM,
    },
    // Abort teardown can restore composer text after Esc; submit only once
    // the turn ended and the composer is empty.
    Step::WaitText {
        text: "Type a message",
        timeout: SETTLE,
    },
    Step::Phase("continue_session"),
    Step::SubmitText("fixture stream"),
    Step::WaitText {
        text: "assistant stream part one",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "part two",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

/// Pages the approval detail down until the suffix shows. Each PageDown waits
/// for its repaint, so a page that never scrolls fails at the budget.
fn scroll_approval_detail_until_suffix_visible(harness: &mut PtyHarness) -> Result<()> {
    const MARKER: &str = "DANGEROUS_SUFFIX_INSPECTABLE";
    // Tripwire far above the detail's page count; a detail that keeps
    // scrolling without reaching the marker fails here.
    const MAX_PAGES: usize = 50;
    for _ in 0..MAX_PAGES {
        if harness.screen().contains_text(MARKER) {
            return Ok(());
        }
        let before = harness.screen().contents();
        harness.inject_key(&Key::PageDown)?;
        harness.wait_for_screen("approval detail paged down", SETTLE, |screen| {
            screen.contents() != before
        })?;
    }
    anyhow::bail!(
        "approval detail suffix not visible after {MAX_PAGES} PageDowns\n{}",
        harness.screen().contents()
    )
}
