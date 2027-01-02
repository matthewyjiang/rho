//! A2UI surfaces the `ui` tool shows: drawn in the transcript and operated
//! from the keyboard.

use std::{fs::OpenOptions, io::Write};

use anyhow::Result;

use super::{fixture_release::release_fixture, DEFAULT_SIZE, STARTUP, STREAM};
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
    Step::Phase("required_field_is_quiet_until_left"),
    Step::AssertText("a name is required"),
    Step::AssertTextGone("! a name is required"),
    Step::Custom(assert_single_requirement),
    Step::Key(Key::Up),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "disabled until its checks pass",
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::WaitText {
        text: "! a name is required",
        timeout: STREAM,
    },
    Step::Key(Key::Up),
    Step::WaitText {
        text: "Tab move  Enter edit",
        timeout: STREAM,
    },
    Step::AssertText("! a name is required"),
    Step::Phase("edit_each_control"),
    Step::Key(Key::Enter),
    Step::Key(Key::Char('A')),
    Step::Key(Key::Char('d')),
    Step::Key(Key::Char('a')),
    Step::WaitTextGone {
        text: "a name is required",
        timeout: STREAM,
    },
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

fn assert_single_requirement(harness: &mut PtyHarness) -> Result<()> {
    anyhow::ensure!(
        harness
            .screen()
            .contents()
            .matches("a name is required")
            .count()
            == 1,
        "the field and Submit must share their required message:\n{}",
        harness.screen().debug_dump()
    );
    Ok(())
}

fn type_grace(harness: &mut PtyHarness) -> Result<()> {
    harness.inject_key(&Key::Text("Grace".to_owned()))
}

pub(super) const FORM: Scenario = Scenario::new(
    "surface_form",
    "Edit a waiting ui call's form from the keyboard and submit it",
    TALL,
    FORM_STEPS,
    /*smoke*/ false,
);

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
    Step::WaitText {
        text: "> draft",
        timeout: STREAM,
    },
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
    super::STOP_TURN,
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

/// Holds the board's turn until the user is on the second item.
const BOARD_RELEASE: &str = ".rho-fixture-release-board";

/// One turn that shows two items, waits for [`BOARD_RELEASE`], and then
/// removes the first.
const SHOW_BOARD: &str = concat!(
    r#"fixture tools call [{"tool":"ui","arguments":{"surface":"board","express":""#,
    r#"root = Column([q1, q2])\n"#,
    r#"q1 = Collapsible(\"First item\", Text(\"first details\"), actions=[merge])\n"#,
    r#"merge = Button(Text(\"Merge\"), action=Event(\"answer\", {choice: \"merge\"}))\n"#,
    r#"q2 = Collapsible(\"Second item\", Text(\"second details\"), actions=[file, keyring])\n"#,
    r#"file = Button(Text(\"File\"), action=Event(\"answer\", {choice: \"file\"}))\n"#,
    r#"keyring = Button(Text(\"Keyring\"), action=Event(\"answer\", {choice: \"keyring\"}))"}},"#,
    r#"{"tool":"bash","arguments":{"command":"until [ -e .rho-fixture-release-board ]; do sleep 0.05; done"}},"#,
    r#"{"tool":"ui","arguments":{"surface":"board","express":"#,
    r#""surface(\"board\", update=true)\nroot = Column([q2])"}}]"#,
);

/// The prompt is on the screen too, so these wait for rows with their marker.
const BOARD_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText(SHOW_BOARD),
    Step::WaitText {
        text: "▸ Second item",
        timeout: STREAM,
    },
    Step::Phase("open_the_second_item"),
    Step::Key(Key::Alt('u')),
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "▾ Second item",
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Phase("the_first_item_goes"),
    Step::Custom(|harness| release_fixture(harness, BOARD_RELEASE)),
    Step::WaitText {
        text: "tools calls complete: 3",
        timeout: STREAM,
    },
    Step::WaitTextGone {
        text: "▸ First item",
        timeout: STREAM,
    },
    Step::AssertText("▾ Second item"),
    Step::Phase("the_keyboard_is_still_on_the_same_answer"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: r#"surface action delivered: answer choice="keyring""#,
        timeout: STREAM,
    },
    Step::Phase("the_answer_is_one_line_that_opens"),
    Step::AssertText("↳ Second item: Keyring"),
    Step::AssertTextGone("on surface board"),
    Step::Key(Key::Esc),
    Step::Key(Key::Ctrl('o')),
    Step::WaitText {
        text: "on surface board",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const BOARD: Scenario = Scenario::new(
    "surface_board",
    "An open item and the keyboard on its answer stay when another item goes, and the answer shows",
    TALL,
    BOARD_STEPS,
    /*smoke*/ false,
);

pub(super) const NEXT_WAITING: Scenario = Scenario::new(
    "surface_next_waiting",
    "Alt+U reveals hidden questions in order, then reaches a later surface that waits for nothing, and wraps",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText(concat!(
            r#"fixture tools call [{"tool":"ui","arguments":{"surface":"board","express":""#,
            r#"root = Column([group, send])\n"#,
            r#"group = Collapsible(\"Settings\", Column([first, second]))\n"#,
            r#"first = Collapsible(\"First question\", Text(\"First details\"), waits=true)\n"#,
            r#"second = Collapsible(\"Second question\", Text(\"Second details\"), waits=true)\n"#,
            r#"send = Button(Text(\"Send\"), action=Event(\"answers\"))"}}]"#,
        )),
        Step::WaitText {
            text: "2 need you · Alt+U",
            timeout: STREAM,
        },
        Step::Key(Key::Alt('u')),
        Step::WaitText {
            text: "▾ First question",
            timeout: STREAM,
        },
        Step::AssertText("▸ Second question"),
        Step::AssertTextGone("2 need you · Alt+U"),
        Step::Key(Key::Alt('u')),
        Step::WaitText {
            text: "▾ Second question",
            timeout: STREAM,
        },
        Step::Key(Key::Alt('u')),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "▸ First question",
            timeout: STREAM,
        },
        Step::AssertText("▾ Second question"),
        Step::Key(Key::Esc),
        // Nothing here waits, and no other key reaches it.
        Step::SubmitText(concat!(
            r#"fixture tools call [{"tool":"ui","arguments":{"surface":"notes","express":""#,
            r#"root = Collapsible(\"Optional notes\", Text(\"More\"))"}}]"#,
        )),
        Step::WaitText {
            text: r#"{"surfaceId":"notes","waiting":0}"#,
            timeout: STREAM,
        },
        Step::Key(Key::Alt('u')),
        Step::WaitText {
            text: "▾ First question",
            timeout: STREAM,
        },
        Step::Key(Key::Alt('u')),
        Step::Key(Key::Alt('u')),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "▾ Optional notes",
            timeout: STREAM,
        },
        Step::Key(Key::Alt('u')),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "▸ First question",
            timeout: STREAM,
        },
        Step::Key(Key::Esc),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);

/// One turn that shows two questions with one Send button, and runs until
/// [`BOARD_RELEASE`].
const SHOW_QUESTIONS: &str = concat!(
    r#"fixture tools call [{"tool":"ui","arguments":{"surface":"board","express":""#,
    r#"root = Column([q1, q2, send])\n"#,
    r#"q1 = Collapsible(\"Token store?\", Text(\"first details\"), actions=[store])\n"#,
    r#"store = ChoicePicker(variant=\"mutuallyExclusive\", options=[{label: \"File\", value: \"file\"}, {label: \"Keyring\", value: \"keyring\"}], value=$/a/store, displayStyle=\"chips\")\n"#,
    r#"q2 = Collapsible(\"Changelog?\", Text(\"second details\"), actions=[log])\n"#,
    r#"log = ChoicePicker(variant=\"mutuallyExclusive\", options=[{label: \"Yes\", value: \"yes\"}, {label: \"No\", value: \"no\"}], value=$/a/log, displayStyle=\"chips\")\n"#,
    r#"send = Button(Text(\"Send answers\"), \"primary\", Event(\"answers\", {a: $/a}))"}},"#,
    r#"{"tool":"bash","arguments":{"command":"until [ -e .rho-fixture-release-board ]; do sleep 0.05; done"}}]"#,
);

/// Keyboard stops: Token store?, File, Keyring, Changelog?, Yes, No, Send.
/// `Alt+U` starts at the first.
const SENT_CHOICE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText(SHOW_QUESTIONS),
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::Phase("answer_one_question_and_send"),
    Step::Key(Key::Alt('u')),
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "● File",
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "✓ Send answers",
        timeout: STREAM,
    },
    Step::Phase("the_sent_choice_is_locked_and_the_open_question_is_not"),
    Step::Key(Key::Alt('u')),
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Enter), // File, which takes back a choice not sent
    Step::WaitText {
        text: "answer already sent",
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Enter), // Keyring
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Enter), // Yes
    Step::WaitText {
        text: "● Yes",
        timeout: STREAM,
    },
    Step::AssertText("● File"),
    Step::AssertText("○ Keyring"),
    Step::Phase("the_turn_ends_and_the_choice_is_open_again"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::Custom(|harness| release_fixture(harness, BOARD_RELEASE)),
    Step::WaitText {
        text: r#"surface action delivered: answers a={"store":["file"]}"#,
        timeout: STREAM,
    },
    Step::WaitText {
        text: "Type a message",
        timeout: STREAM,
    },
    Step::Key(Key::Alt('u')),
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "● Keyring",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const SENT_CHOICE: Scenario = Scenario::new(
    "surface_sent_choice",
    "A choice Send carried can't be changed until the turn ends; others can",
    TALL,
    SENT_CHOICE_STEPS,
    /*smoke*/ false,
);

/// One turn that shows twenty items, enough for a search, and leaves them.
const SHOW_LONG_LIST: &str = concat!(
    r#"fixture tools call [{"tool":"ui","arguments":{"surface":"branches","express":""#,
    r#"$/items = [{t:\"item-01\"},{t:\"item-02\"},{t:\"item-03\"},{t:\"item-04\"},"#,
    r#"{t:\"item-05\"},{t:\"item-06\"},{t:\"item-07\"},{t:\"item-08\"},{t:\"item-09\"},"#,
    r#"{t:\"item-10\"},{t:\"item-11\"},{t:\"item-12\"},{t:\"item-13\"},{t:\"item-14\"},"#,
    r#"{t:\"item-15\"},{t:\"item-16\"},{t:\"item-17\"},{t:\"item-18\"},{t:\"item-19\"},"#,
    r#"{t:\"item-20\"}]\n"#,
    r#"root = List(_template($/items, row))\n"#,
    r#"row = Collapsible($t, Text(\"Stale\"), actions=[keep])\n"#,
    r#"keep = Button(Text(\"Keep\"), action=Event(\"keep\", {item: $t}))"}}]"#,
);

/// The space tells it from `11 of 20`, which one typed character finds.
const ONE_MATCH: &str = " 1 of 20";

const SEARCH_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText(SHOW_LONG_LIST),
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    Step::Phase("typing_searches"),
    Step::Key(Key::Alt('u')),
    Step::WaitText {
        text: FOCUSED,
        timeout: STREAM,
    },
    Step::Key(Key::Char('1')),
    Step::Key(Key::Char('8')),
    Step::WaitText {
        text: ONE_MATCH,
        timeout: STREAM,
    },
    Step::AssertText("▸ item-18"),
    Step::AssertTextGone("▸ item-01"),
    Step::Phase("esc_clears_and_keeps_the_keyboard"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "▸ item-01",
        timeout: STREAM,
    },
    Step::AssertText(FOCUSED),
    Step::Phase("the_found_items_button_answers_for_it"),
    Step::Key(Key::Char('1')),
    Step::Key(Key::Char('8')),
    Step::WaitText {
        text: ONE_MATCH,
        timeout: STREAM,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: r#"surface action delivered: keep item="item-18""#,
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const SEARCH: Scenario = Scenario::new(
    "surface_search",
    "Search a long list from the keyboard and press a found item's button",
    TALL,
    SEARCH_STEPS,
    /*smoke*/ false,
);
