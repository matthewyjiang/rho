//! A2UI surfaces the `ui` tool shows: drawn in the transcript and operated
//! from the keyboard.

use std::{fs::OpenOptions, io::Write};

use anyhow::Result;

use super::{DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    keys::Key,
    scenario::{Scenario, Step},
    PtyHarness, PtySize,
};

/// Rows enough for a whole surface above the lines that follow its call:
/// these scenarios read its first line after the transcript has grown.
const TALL: PtySize = PtySize {
    rows: 40,
    cols: 100,
};

/// The hint under a surface the keyboard is on.
const FOCUSED: &str = "Tab move";

/// The hint under a surface the keyboard can move to.
const REACHABLE: &str = "Alt+U interact";

const FORM_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture surface"),
    Step::Phase("surface_takes_the_keyboard"),
    Step::WaitText {
        text: "Team signup",
        timeout: STREAM,
    },
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    Step::Phase("edit_each_control"),
    Step::Key(Key::Enter),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::WaitText {
        text: "a name is required",
        timeout: STREAM,
    },
    Step::Custom(type_grace),
    Step::Key(Key::Enter),
    Step::WaitTextGone {
        text: "a name is required",
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Char(' ')),
    Step::WaitText {
        text: "■ Email me updates",
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "● Pro",
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Right),
    Step::Phase("submit"),
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: r#"surface call returned: submit name="Grace" notify=true plan=["pro"] seats=4"#,
        timeout: STREAM,
    },
    Step::Phase("keyboard_returns_to_the_composer"),
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::ExitCommand,
];

fn type_grace(harness: &mut PtyHarness) -> Result<()> {
    harness.inject_key(&Key::Text("Grace".to_owned()))
}

pub(super) const FORM: Scenario = Scenario::new(
    "surface_form",
    "Edit a waiting ui call's form from the keyboard and submit it",
    DEFAULT_SIZE,
    FORM_STEPS,
    /*smoke*/ false,
);

fn typing_reached_the_composer(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_text("draft", STREAM)?;
    if harness.screen().contains_text("Adadraft") {
        anyhow::bail!(
            "typing after Esc went to the surface's field:\n{}",
            harness.screen().debug_dump()
        );
    }
    Ok(())
}

/// The keyboard's button shows without color, which this scenario has none of.
fn cancel_is_filled(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("Cancel filled in reverse video", STREAM, |screen| {
        (0..screen.rows()).any(|row| {
            let filled: String = screen
                .inverse_columns(row)
                .into_iter()
                .filter_map(|col| screen.cell(row, col))
                .map(|cell| cell.contents)
                .collect();
            filled.replace(' ', "") == "[Cancel]"
        })
    })
}

const ESCAPE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture surface"),
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    Step::Phase("esc_returns_to_the_composer"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::TypeText("draft"),
    Step::Custom(typing_reached_the_composer),
    Step::Phase("chord_returns_to_the_surface"),
    Step::Key(Key::Alt('u')),
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    // Keys the surface has no use for must not edit the draft behind it;
    // `draft_survived` below checks the draft is whole.
    Step::Key(Key::Backspace),
    Step::Key(Key::Ctrl('w')),
    Step::Key(Key::Ctrl('z')),
    Step::Key(Key::End),
    // From the first control, back past the last one to Cancel.
    Step::Key(Key::Up),
    Step::Key(Key::Up),
    Step::Custom(cancel_is_filled),
    Step::Key(Key::Enter),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "surface call returned: cancel",
        timeout: STREAM,
    },
    Step::Phase("draft_survived"),
    Step::AssertText("> draft"),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::WaitTextGone {
        text: "> draft",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const ESCAPE: Scenario = Scenario::new(
    "surface_escape",
    "Esc leaves a surface for the composer and Alt+U returns to it",
    DEFAULT_SIZE,
    ESCAPE_STEPS,
    /*smoke*/ false,
)
.with_env(&[("NO_COLOR", "1")]);

fn take_the_controls_away(harness: &mut PtyHarness) -> Result<()> {
    super::release_fixture(harness, ".rho-fixture-release-surface-replace")
}

const ABORT_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture surface replaced"),
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::Phase("the_control_goes_away_under_the_keyboard"),
    Step::TypeText("hello again"),
    Step::WaitText {
        text: "> hello again",
        timeout: STREAM,
    },
    Step::Key(Key::Alt('u')),
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    Step::Custom(take_the_controls_away),
    Step::WaitText {
        text: "Signup is closed.",
        timeout: STREAM,
    },
    Step::Phase("abort_then_send_the_draft"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "interrupted",
        timeout: STREAM,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "fixture response: hello again",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const ABORT: Scenario = Scenario::new(
    "surface_abort",
    "Abort the turn after a control went away, and send the waiting draft",
    TALL,
    ABORT_STEPS,
    /*smoke*/ false,
);

const IDLE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture surface gallery"),
    Step::Phase("returned_call_leaves_the_composer_alone"),
    Step::WaitText {
        text: "surface call returned",
        timeout: STREAM,
    },
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::Phase("operate_the_surface"),
    Step::Key(Key::Alt('u')),
    Step::WaitText {
        text: "Tab move  Left/Right change",
        timeout: STREAM,
    },
    Step::Key(Key::Right),
    Step::WaitText {
        text: "Architecture diagram",
        timeout: STREAM,
    },
    Step::Phase("open_the_section_then_use_its_action"),
    Step::Key(Key::Tab), // modal
    Step::Key(Key::Tab), // section title
    Step::WaitText {
        text: "▸ Changes due 2026-01-31",
        timeout: STREAM,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "The selected tags will be applied.",
        timeout: STREAM,
    },
    Step::Key(Key::Tab), // Docs
    Step::Key(Key::Tab), // Apply
    Step::Key(Key::Enter),
    Step::WaitText {
        text: r#"surface action delivered: apply tags=["rust"] when="2026-01-31""#,
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const IDLE: Scenario = Scenario::new(
    "surface_idle_action",
    "Act on a surface whose call returned; the idle session wakes to read it",
    DEFAULT_SIZE,
    IDLE_STEPS,
    /*smoke*/ false,
);

/// [`IDLE`] in minimal mode, where the surface's top is in scrollback by the
/// time the keyboard moves to it.
pub(super) const IDLE_MINIMAL: Scenario = Scenario::new(
    "surface_idle_action_minimal",
    "Act on a surface partly in native scrollback, in minimal mode",
    DEFAULT_SIZE,
    IDLE_STEPS,
    /*smoke*/ false,
)
.with_args(&["--minimal"]);

fn drawn_once_after_reset(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_text("Component gallery", STREAM)?;
    harness.wait_for_text(REACHABLE, STREAM)?;
    let drawn = harness
        .screen()
        .contents()
        .matches("Component gallery")
        .count();
    anyhow::ensure!(
        drawn == 1,
        "the replay drew the surface {drawn} times:\n{}",
        harness.screen().debug_dump()
    );
    Ok(())
}

const RESET_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture surface gallery"),
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::WaitText {
        text: "Type a message",
        timeout: STREAM,
    },
    Step::Key(Key::Alt('u')),
    Step::Key(Key::Up),
    Step::Key(Key::Up),
    Step::Key(Key::Up),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "The selected tags will be applied.",
        timeout: STREAM,
    },
    Step::Key(Key::Esc),
    Step::SubmitText("hello second"),
    Step::WaitText {
        text: "fixture response: hello second",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "Type a message",
        timeout: STREAM,
    },
    Step::Phase("restore_the_first_turn"),
    Step::SubmitText("/tree"),
    Step::WaitText {
        text: "Conversation tree",
        timeout: STREAM,
    },
    // The picker opens on the active turn, the second.
    Step::Key(Key::Up),
    Step::Key(Key::Enter),
    Step::WaitTextGone {
        text: "fixture response: hello second",
        timeout: STREAM,
    },
    Step::Custom(drawn_once_after_reset),
    Step::WaitText {
        text: "The selected tags will be applied.",
        timeout: STREAM,
    },
    Step::Phase("replayed_surface_still_acts"),
    Step::Key(Key::Alt('u')),
    Step::Key(Key::Right),
    Step::WaitText {
        text: "Architecture diagram",
        timeout: STREAM,
    },
    Step::Key(Key::Up),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "surface action delivered: apply",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const RESET: Scenario = Scenario::new(
    "surface_reset",
    "A reset replay rebuilds a surface once, and it still takes actions",
    TALL,
    RESET_STEPS,
    /*smoke*/ false,
);

fn setup_zen(home: &IsolatedHome) -> Result<()> {
    writeln!(
        OpenOptions::new()
            .append(true)
            .open(&home.client_settings_path)?,
        "zen_mode = true"
    )?;
    Ok(())
}

const ZEN_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture surface"),
    Step::Phase("waiting_surface_shows_without_its_card"),
    Step::WaitText {
        text: "Team signup",
        timeout: STREAM,
    },
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    Step::Key(Key::Up),
    Step::Key(Key::Up),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "surface call returned: cancel",
        timeout: STREAM,
    },
    Step::Phase("returned_surface_stays"),
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::AssertText("Team signup"),
    Step::ExitCommand,
];

pub(super) const ZEN: Scenario = Scenario::new(
    "surface_zen",
    "Zen mode hides the ui call's card and keeps its surface",
    TALL,
    ZEN_STEPS,
    /*smoke*/ false,
)
.with_setup(setup_zen);

fn type_search(harness: &mut PtyHarness) -> Result<()> {
    harness.inject_key(&Key::Text("oslo 21".to_owned()))
}

const ITEMS_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture surface items"),
    Step::WaitText {
        text: "▌ ▸ ✗ Freezer 7",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "↓ ",
        timeout: STREAM,
    },
    Step::Phase("search"),
    Step::Key(Key::Char('/')),
    Step::Custom(type_search),
    Step::WaitText {
        text: "1 of 30",
        timeout: STREAM,
    },
    Step::Key(Key::Enter),
    Step::Key(Key::Char('x')),
    Step::WaitTextGone {
        text: "1 of 30",
        timeout: STREAM,
    },
    Step::Phase("filter"),
    Step::Key(Key::Char('f')),
    Step::WaitText {
        text: "□ Bern 10",
        timeout: STREAM,
    },
    Step::Key(Key::Down),
    Step::Key(Key::Down),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "■ Bern 10",
        timeout: STREAM,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "10 of 30",
        timeout: STREAM,
    },
    Step::Phase("open_and_answer"),
    Step::Key(Key::Right),
    Step::WaitText {
        text: "Alarm  Yes",
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: r#"surface call returned: answer answer="Keep" item="f7""#,
        timeout: STREAM,
    },
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const ITEMS: Scenario = Scenario::new(
    "surface_items",
    "Search, filter, open and answer an item of a long list",
    TALL,
    ITEMS_STEPS,
    /*smoke*/ false,
);
