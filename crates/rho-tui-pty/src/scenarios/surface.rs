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
    // From the first control, back past the last one, the Apply button.
    Step::Key(Key::Up),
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

/// A prompt whose turn makes one `ui` call on the surface `list` for each
/// Express block, already escaped for JSON.
macro_rules! show_list {
    ($first:expr $(, $rest:expr)* $(,)?) => {
        concat!(
            r#"fixture tools call [{"tool":"ui","arguments":{"surface":"list","express":""#,
            $first,
            $(r#""}},{"tool":"ui","arguments":{"surface":"list","express":""#, $rest,)*
            r#""}}]"#,
        )
    };
}

/// An item with a button on its line and details behind its title.
macro_rules! item {
    ($id:literal, $title:literal, $details:literal) => {
        concat!(
            r"\n",
            $id,
            r#" = Row([Modal(Button(Row([Icon(\"help\"), Text(\"**"#,
            $title,
            r#"**\")]), \"borderless\", Event(\"open\")), Text(\""#,
            $details,
            r#"\")), Button(Text(\"Skip\"), action=Event(\"skip\"))])"#,
        )
    };
}

const DISCLOSURE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText(show_list!(concat!(
        r"root = Column([one, two])",
        item!("one", "First", "first details"),
        item!("two", "Second", "second details"),
    ))),
    Step::WaitText {
        text: "tools calls complete: 1:",
        timeout: STREAM,
    },
    Step::AssertText("▸ ? First    Skip"),
    Step::AssertText("▸ ? Second    Skip"),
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
        text: "│ second details",
        timeout: STREAM,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: REACHABLE,
        timeout: STREAM,
    },
    // Leaving the first item out shows the surface again as a delete and a
    // create, and the next call only moves it.
    Step::Phase("another_item_goes_and_the_surface_moves"),
    Step::SubmitText(show_list!(
        r#"surface(\"list\", update=true)\nroot = Column([two, Text($/note)])"#,
        r#"$/note = \"moved\""#,
    )),
    Step::WaitText {
        text: "tools calls complete: 2:",
        timeout: STREAM,
    },
    Step::AssertText("│ moved"),
    Step::AssertText("▾ ? Second    Skip"),
    Step::AssertText("│ second details"),
    Step::Phase("the_open_item_goes_and_comes_back"),
    Step::SubmitText(show_list!(
        r#"surface(\"list\", update=true)\nroot = Column([Text(\"empty\")])"#,
        concat!(
            r#"surface(\"list\", update=true)\nroot = Column([two, Text(\"back\")])"#,
            item!("two", "Second", "second details"),
        ),
    )),
    Step::WaitText {
        text: "│ back",
        timeout: STREAM,
    },
    Step::AssertText("▸ ? Second    Skip"),
    Step::ExitCommand,
];

pub(super) const DISCLOSURE: Scenario = Scenario::new(
    "surface_disclosure",
    "An item opened in place stays open while later calls change the surface",
    TALL,
    DISCLOSURE_STEPS,
    /*smoke*/ false,
);
