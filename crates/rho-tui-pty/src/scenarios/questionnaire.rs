//! Questionnaire and approval choices: keyboard and pointer selection and
//! confirmation.

use anyhow::Result;
use unicode_width::UnicodeWidthStr;

use super::{hover_clicks::wait_for_span_bold, DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    harness::WaitTimeout,
    keys::{Key, MouseButton},
    scenario::{Scenario, Step},
    PtyHarness,
};

const QUESTIONNAIRE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture questionnaire"),
    Step::WaitText {
        text: "Choose one color",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "A warm primary color",
        timeout: STREAM,
    },
    // The key hints show once the form takes keys.
    Step::WaitText {
        text: "Enter submit",
        timeout: STREAM,
    },
    Step::Key(Key::Down),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "questionnaire response observed exactly 1 time",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const QUESTIONNAIRE_SCENARIO: Scenario = Scenario::new(
    "questionnaire",
    "Exercise questionnaire keyboard selection and submission",
    DEFAULT_SIZE,
    QUESTIONNAIRE_STEPS,
    /*smoke*/ false,
);

pub(super) const PROMPT_SCROLL: Scenario = Scenario::new(
    "questionnaire_prompt_scroll",
    "Page through a long plain-text prompt without losing the choices",
    super::PtySize { rows: 20, cols: 64 },
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText(concat!(
            r#"fixture tools call {"tool":"questionnaire","arguments":{"title":"Review","questions":[{"type":"choice","question":"Destination 123\n"#,
            r#"Line 01\nLine 02\nLine 03\nLine 04\nLine 05\nLine 06\nLine 07\nLine 08\n"#,
            r#"Line 09\nLine 10\nLine 11\nLine 12\nLine 13\nLine 14\nLine 15\nLast line", "choices":["Do not send","Send now"]}]}}"#,
        )),
        Step::WaitText {
            text: "PgUp/PgDn",
            timeout: STREAM,
        },
        Step::AssertText("▸ Destination 123"),
        Step::AssertText("Do not send"),
        Step::Key(Key::PageDown),
        Step::Key(Key::PageDown),
        Step::Key(Key::PageDown),
        Step::WaitText {
            text: "  Last line",
            timeout: STREAM,
        },
        Step::AssertText("Send now"),
        Step::Key(Key::PageUp),
        Step::Key(Key::PageUp),
        Step::Key(Key::PageUp),
        Step::WaitText {
            text: "▸ Destination 123",
            timeout: STREAM,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "tools calls complete: 1",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);

const CLICK: WaitTimeout = WaitTimeout::secs(10, "choice click");

/// 1-based SGR cell of the lowest on-screen occurrence of `needle`. The
/// composer sits below the transcript, whose tool cards can echo choice labels.
fn click_cell(harness: &PtyHarness, needle: &str) -> Result<(u16, u16)> {
    for (row, line) in harness.screen().rows_text().iter().enumerate().rev() {
        if let Some(offset) = line.find(needle) {
            let column = UnicodeWidthStr::width(&line[..offset]);
            return Ok((column as u16 + 1, row as u16 + 1));
        }
    }
    anyhow::bail!("'{needle}' not found:\n{}", harness.screen().debug_dump());
}

fn click(harness: &mut PtyHarness, (column, row): (u16, u16)) -> Result<()> {
    harness.mouse(MouseButton::Left, column, row, true)?;
    harness.mouse(MouseButton::Left, column, row, false)
}

/// Two clicks on one cell. Moving away first ends any earlier click sequence,
/// so a single click just before cannot pair with the first of these.
fn double_click(harness: &mut PtyHarness, cell: (u16, u16)) -> Result<()> {
    harness.mouse_move(1, 1)?;
    click(harness, cell)?;
    click(harness, cell)
}

// Covers: hovering an unfocused questionnaire choice lifts its label and
// leaving drops the lift; one click moves the selection without submitting,
// and a double click confirms like Enter.
// Owner: interactive UX (PTY).
fn click_then_double_click_questionnaire_choice(harness: &mut PtyHarness) -> Result<()> {
    // `red` is the focused default; `blue` renders as a plain row.
    let blue = click_cell(harness, "blue")?;
    let len = "blue".len() as u16;
    wait_for_span_bold(harness, blue, len, false, "blue starts unlifted")?;
    harness.mouse_move(blue.0, blue.1)?;
    wait_for_span_bold(harness, blue, len, true, "hover did not lift blue")?;
    harness.mouse_move(1, 1)?;
    wait_for_span_bold(
        harness,
        blue,
        len,
        false,
        "the lift stayed after the pointer left",
    )?;
    click(harness, blue)?;
    harness.wait_for_text("→ ● blue", CLICK)?;
    if harness
        .screen()
        .contains_text("questionnaire response observed")
    {
        anyhow::bail!("a single click submitted the questionnaire");
    }
    double_click(harness, blue)?;
    harness.wait_for_text("questionnaire response observed exactly 1 time", STREAM)?;
    harness.wait_for_text("\"answer\":\"blue\"", STREAM)
}

const QUESTIONNAIRE_CLICK_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture questionnaire"),
    Step::WaitText {
        text: "A cool primary color",
        timeout: STREAM,
    },
    // The fixture's `reason`, which only the questionnaire composer shows.
    Step::WaitText {
        text: "Validate exactly-once host input delivery.",
        timeout: STREAM,
    },
    Step::Phase("click_choice"),
    Step::Custom(click_then_double_click_questionnaire_choice),
    Step::ExitCommand,
];

fn setup_supervised(home: &IsolatedHome) -> Result<()> {
    let config = std::fs::read_to_string(&home.config_path)?;
    std::fs::write(
        &home.config_path,
        config.replacen(
            "permission_mode = \"bypass\"\n",
            "permission_mode = \"supervised\"\n",
            1,
        ),
    )?;
    Ok(())
}

// Covers: a single click only moves the approval highlight and never resolves
// it; a double click resolves it and resumes the turn, the same path as Enter.
// Owner: interactive UX (PTY).
fn double_click_allow_once(harness: &mut PtyHarness) -> Result<()> {
    let allow = click_cell(harness, "Allow once")?;
    click(harness, allow)?;
    // The highlight repaint follows the click, so the prompt state is settled.
    harness.wait_for_text("→ Allow once", CLICK)?;
    let screen = harness.screen();
    if !screen.contains_text("Allow for session")
        || screen.contains_text("reviewing harmless fixturesegment-01")
    {
        anyhow::bail!(
            "a single click resolved the approval:\n{}",
            screen.debug_dump()
        );
    }
    double_click(harness, allow)?;
    // Joined printf output only exists if the command actually ran; the
    // follow-up fixture reply would also appear after a denial.
    harness.wait_for_text("reviewing harmless fixturesegment-01", STREAM)?;
    harness.wait_for_text("fixture response: fixture approval long", STREAM)
}

const APPROVAL_CLICK_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("fixture approval long"),
    Step::WaitText {
        text: "Allow for session",
        timeout: STREAM,
    },
    Step::Phase("click_allow"),
    Step::Custom(double_click_allow_once),
    Step::ExitCommand,
];

pub(super) const QUESTIONNAIRE_CLICK_SCENARIO: Scenario = Scenario::new(
    "questionnaire_click",
    "Select a questionnaire choice with a click and submit with a double click",
    DEFAULT_SIZE,
    QUESTIONNAIRE_CLICK_STEPS,
    /*smoke*/ false,
);

pub(super) const APPROVAL_CLICK_SCENARIO: Scenario = Scenario::new(
    "approval_click",
    "Allow a supervised approval with a double click and resume the turn",
    DEFAULT_SIZE,
    APPROVAL_CLICK_STEPS,
    /*smoke*/ false,
)
.with_setup(setup_supervised);
