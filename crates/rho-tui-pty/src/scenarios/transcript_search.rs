//! Ctrl+F finds text in the rendered transcript, scrolls to each match, and
//! Esc returns to where the search started.

use crate::{
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
};

use super::{
    assert_helpers::wait_for_turn_completion_after, DEFAULT_SIZE, SETTLE, STARTUP, STREAM,
};

const LAST_LINE: &str = "fixture bulk one line 180";

// Covers: typing a query scrolls the viewport to the nearest earlier match,
// Down wraps from the newest match to the oldest, Up steps back, Esc restores
// the live bottom, and Enter keeps the found position.
// Owner: interactive TUI transcript search.
pub(super) const TRANSCRIPT_SEARCH_SCENARIO: Scenario = Scenario::new(
    "transcript_search",
    "Find transcript text with Ctrl+F, step between matches, and restore or keep the view",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("seed_transcript"),
        Step::SubmitText("fixture bulk one"),
        Step::Custom(|harness| wait_for_turn_completion_after(harness, LAST_LINE)),
        Step::Phase("incremental_find"),
        Step::Key(Key::Ctrl('f')),
        Step::WaitText {
            text: "Esc cancel",
            timeout: SETTLE,
        },
        Step::TypeIntoField("LINE 007"),
        Step::WaitText {
            text: "fixture bulk one line 007",
            timeout: SETTLE,
        },
        Step::WaitTextGone {
            text: LAST_LINE,
            timeout: SETTLE,
        },
        Step::Phase("esc_restores_bottom"),
        Step::Key(Key::Esc),
        Step::WaitText {
            text: LAST_LINE,
            timeout: SETTLE,
        },
        Step::WaitTextGone {
            text: "fixture bulk one line 007",
            timeout: SETTLE,
        },
        Step::Phase("step_between_matches"),
        Step::Key(Key::Ctrl('f')),
        Step::TypeIntoField("line 0"),
        Step::WaitText {
            text: "fixture bulk one line 099",
            timeout: SETTLE,
        },
        // Newest match is focused first; Down wraps to the oldest.
        Step::Key(Key::Down),
        Step::WaitText {
            text: "fixture bulk one line 001",
            timeout: SETTLE,
        },
        Step::Key(Key::Up),
        Step::WaitText {
            text: "fixture bulk one line 099",
            timeout: SETTLE,
        },
        Step::Phase("enter_keeps_position"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Type a message",
            timeout: SETTLE,
        },
        Step::AssertText("fixture bulk one line 099"),
        Step::WaitTextGone {
            text: LAST_LINE,
            timeout: SETTLE,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);

// Covers: a folded shell card shows the error at the end of its output; find
// counts text the fold hides, opens only the card its focus is in, folds it
// again on the way out and on Esc, and Enter leaves it open.
// Owner: interactive TUI transcript search.
pub(super) const TRANSCRIPT_SEARCH_FOLDED_SCENARIO: Scenario = Scenario::new(
    "transcript_search_folded",
    "Find text that folded cards hide",
    // Both cards stay on screen.
    PtySize {
        rows: 60,
        cols: 100,
    },
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("seed_cards"),
        Step::SubmitText(
            r#"fixture tools call [{"tool":"bash","arguments":{"command":"seq -f 'alpha %02g' 40"}},{"tool":"bash","arguments":{"command":"seq -f 'beta %02g' 40; printf 'bro%s\n' ken >&2; exit 3"}}]"#,
        ),
        Step::WaitText {
            text: "tools calls complete: 2",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        Step::AssertText("broken"),
        Step::AssertText("alpha 40"),
        Step::AssertTextGone("a 20"),
        Step::Phase("open_the_card_a_match_is_in"),
        Step::Key(Key::Ctrl('f')),
        Step::TypeIntoField("a 20"),
        Step::WaitText {
            text: "2/2",
            timeout: SETTLE,
        },
        Step::WaitText {
            text: "beta 20",
            timeout: SETTLE,
        },
        Step::AssertTextGone("alpha 20"),
        Step::Phase("fold_it_on_the_way_out"),
        Step::Key(Key::Up),
        Step::WaitText {
            text: "alpha 20",
            timeout: SETTLE,
        },
        Step::AssertText("1/2"),
        Step::AssertTextGone("beta 20"),
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "alpha 20",
            timeout: SETTLE,
        },
        Step::Phase("enter_keeps_it_open"),
        Step::Key(Key::Ctrl('f')),
        // The prompt is drawn, so the paste edits a query already searched.
        Step::WaitText {
            text: "Esc cancel",
            timeout: SETTLE,
        },
        Step::Paste("a 40"),
        Step::WaitText {
            text: "2/2",
            timeout: SETTLE,
        },
        Step::Key(Key::Backspace),
        Step::Key(Key::Backspace),
        Step::Paste("20"),
        Step::WaitText {
            text: "beta 20",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Type a message",
            timeout: SETTLE,
        },
        Step::AssertText("beta 20"),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);
