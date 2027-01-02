use std::fs;

use super::{daemon_resume::write_daemon_config, SETTLE, STARTUP};
use crate::{
    env::IsolatedHome,
    keys::Key,
    scenario::{Scenario, Step},
    PtySize,
};
use anyhow::Result;

pub(super) fn setup(home: &IsolatedHome) -> Result<()> {
    write_daemon_config(home)?;
    fs::write(
        home.workspace.join("build.star"),
        r#"extension(api="experimental-1",name="Build",version="0.1.0",description="Summarize build failures",runs=["cargo"])
"#,
    )?;
    Ok(())
}

pub(super) const SCENARIO: Scenario = Scenario::new(
    "extension_install",
    "Review, add and remove a local extension without granting access",
    PtySize {
        rows: 36,
        cols: 100,
    },
    &[
        Step::WaitText {
            text: "Bypass ·",
            timeout: STARTUP,
        },
        Step::Phase("add"),
        Step::SubmitText("/extensions"),
        Step::WaitText {
            text: "Add extension…",
            timeout: SETTLE,
        },
        Step::Phase("add-narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Phase("source"),
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        // Enter on a built-in one opens its page and turns nothing off.
        Step::Phase("built-in"),
        Step::Key(Key::End),
        Step::WaitText {
            text: "Enter open",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "ACTIONS",
            timeout: SETTLE,
        },
        Step::AssertText("Turn off"),
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "EXTENSIONS",
            timeout: SETTLE,
        },
        Step::Key(Key::Home),
        Step::WaitText {
            text: "Enter add",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Add: rtk",
            timeout: SETTLE,
        },
        Step::TypeIntoField("./build.star"),
        Step::Phase("source-narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Phase("scope"),
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Only this project",
            timeout: SETTLE,
        },
        Step::AssertText("All projects"),
        Step::Phase("scope-narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Phase("review"),
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Add Build?",
            timeout: SETTLE,
        },
        Step::AssertText("Stays off until"),
        Step::AssertText("cargo"),
        Step::Phase("narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Phase("cancel"),
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Only this project",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Add Build?",
            timeout: SETTLE,
        },
        Step::Phase("installed"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "EXTENSIONS",
            timeout: SETTLE,
        },
        Step::AssertText("off"),
        Step::Phase("actions"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "ACTIONS",
            timeout: SETTLE,
        },
        Step::AssertText("Turn on"),
        Step::AssertText("Remove"),
        Step::Phase("remove"),
        Step::Key(Key::End),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Remove Build?",
            timeout: SETTLE,
        },
        Step::AssertText("Settings are kept."),
        Step::Phase("remove-narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Phase("keep"),
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "ACTIONS",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Remove Build?",
            timeout: SETTLE,
        },
        Step::Phase("removed"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Extensions are small scripts",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup)
.with_env(&[("OPENAI_API_KEY", "sk-test-matrix")]);
