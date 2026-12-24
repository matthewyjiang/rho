//! What a finished tool's card says of its output.

use anyhow::{ensure, Result};

use super::{STARTUP, STREAM};
use crate::{
    pty::PtySize,
    scenario::{Scenario, Step},
    PtyHarness,
};

/// Makes a file whose path holds a `:`, writes to both streams in color and
/// fails, then searches that file.
const CALLS: &str = r#"fixture tools call [{"tool":"bash","arguments":{"command":"mkdir a:b; printf 'x\\nneedle: 1\\nneedle: 2\\n' > a:b/c:1.txt; printf '\\033[32mgreen\\033[0m out\\n'; printf '\\033[31mred\\033[0m err\\n' >&2; exit 3"}},{"tool":"grep","arguments":{"pattern":"needle"}}]"#;

// Covers: a shell card shows stderr, apart from stdout, and no escape
// sequence as text, for the agent's commands and for `!` ones; a search card
// counts what the search found.
// Owner: interactive TUI
pub(super) const TOOL_CARD_OUTPUT_SCENARIO: Scenario = Scenario::new(
    "tool_card_output",
    "Show stderr, plain text and true counts on tool cards",
    // Both cards stay on screen.
    PtySize {
        rows: 40,
        cols: 100,
    },
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText(CALLS),
        Step::WaitText {
            text: "tools calls complete: 2",
            timeout: STREAM,
        },
        Step::Custom(|harness| {
            assert_rows(harness, &["green out", "stderr:", "red err"])?;
            assert_rows(harness, &["└ 2 matches in 1 file", "a:b/c:1.txt"])
        }),
        super::TURN_IDLE,
        // `%s` keeps the command's text from matching its output.
        Step::SubmitText("!printf 'inline-%s' warned >&2"),
        Step::WaitText {
            text: "inline-warned",
            timeout: STREAM,
        },
        Step::Custom(|harness| assert_rows(harness, &["stderr:", "inline-warned"])),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);

/// Fails unless the screen shows `want` as whole rows, one below the other.
fn assert_rows(harness: &mut PtyHarness, want: &[&str]) -> Result<()> {
    let rows = harness.screen().rows_text();
    let rows: Vec<&str> = rows.iter().map(|row| row.trim()).collect();
    ensure!(
        rows.windows(want.len()).any(|shown| shown == want),
        "no rows {want:?} on the screen:\n{}",
        harness.screen().contents()
    );
    Ok(())
}
