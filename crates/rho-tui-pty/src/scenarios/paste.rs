use anyhow::Result;

use crate::{
    harness::{PtyHarness, WaitTimeout},
    keys::{encode_paste, Key},
    pty::PtySize,
    scenario::{Scenario, Step},
};

use super::{assert_helpers::wait_for_composer, SETTLE, STARTUP};

const RESPONSE: WaitTimeout = WaitTimeout::secs(20, "paste response");

const PASTE_MULTILINE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("delete_collapsed_paste"),
    // Keep well above PASTE_COLLAPSE_MIN_LINES so this stays an atomic marker.
    Step::Paste(
        "discard one\ndiscard two\ndiscard three\ndiscard four\ndiscard five\ndiscard six\ndiscard seven\ndiscard eight\ndiscard nine\ndiscard ten",
    ),
    Step::WaitText {
        text: "pasted:",
        timeout: SETTLE,
    },
    Step::Key(Key::Backspace),
    Step::SubmitText("fixture stream"),
    Step::WaitText {
        text: "assistant stream part one",
        timeout: RESPONSE,
    },
    Step::WaitText {
        text: "part two",
        timeout: RESPONSE,
    },
    Step::Phase("submit_multiline_paste"),
    Step::Paste("line one\n/not-a-command\nline three"),
    Step::WaitText {
        text: "line three",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "fixture response:",
        timeout: RESPONSE,
    },
    Step::ExitCommand,
];

pub(super) const PASTE_MULTILINE_SCENARIO: Scenario = Scenario::new(
    "paste_multiline",
    "Paste multiline text without treating embedded lines as commands",
    PtySize {
        rows: 28,
        cols: 100,
    },
    PASTE_MULTILINE_STEPS,
    false,
);

// Covers: Esc as a bare byte and a paste in one write, as terminals without
// the kitty keyboard protocol send them, give an Esc and one paste. Typed as
// keys, the line that ends in a tab would send the prompt, the next would run
// `/exit`, and the Enter would act on the picker. The long paste spans reads.
// Owner: interactive TUI terminal input.
pub(super) const PASTE_AFTER_ESC_SCENARIO: Scenario = Scenario::new(
    "paste_after_esc",
    "Paste in the same terminal read as Esc without acting on the pasted keys",
    PtySize {
        rows: 28,
        cols: 100,
    },
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("esc_closes_picker_before_paste"),
        Step::SubmitText("/permissions"),
        Step::WaitText {
            text: "Permission mode · Type to search",
            timeout: SETTLE,
        },
        Step::Custom(paste_lines_that_would_submit),
        Step::AssertTextGone("Permission mode · Type to search"),
        Step::Key(Key::Enter),
        // The whole paste is one prompt: its last line is in the reply.
        Step::WaitText {
            text: "fixture response: first",
            timeout: RESPONSE,
        },
        Step::WaitText {
            text: "last line",
            timeout: RESPONSE,
        },
        super::TURN_IDLE,
        Step::Phase("long_paste"),
        Step::Custom(paste_more_than_one_read),
        Step::Key(Key::Backspace),
        Step::ExitCommand,
    ],
    false,
);

fn esc_and_paste(harness: &mut PtyHarness, text: &str) -> Result<()> {
    let mut bytes = b"\x1b".to_vec();
    bytes.extend(encode_paste(text));
    harness.inject_bytes(&bytes)
}

fn paste_lines_that_would_submit(harness: &mut PtyHarness) -> Result<()> {
    esc_and_paste(harness, "first\t\r/exit\t\rlast line")?;
    wait_for_composer(harness, "last line")?;
    let screen = harness.screen();
    if !screen.contains_text("> first") || screen.contains_text("fixture response") {
        anyhow::bail!("the paste is not whole:\n{}", screen.contents());
    }
    Ok(())
}

fn paste_more_than_one_read(harness: &mut PtyHarness) -> Result<()> {
    esc_and_paste(harness, &"lorem ipsum\r".repeat(500))?;
    wait_for_composer(harness, "[ pasted: 501 lines ]")
}
