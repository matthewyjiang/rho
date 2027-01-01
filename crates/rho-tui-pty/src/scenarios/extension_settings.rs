use std::fs;

use super::{daemon_resume::write_daemon_config, SETTLE, STARTUP};
use crate::{
    env::IsolatedHome,
    keys::Key,
    scenario::{Scenario, Step},
    PtySize,
};
use anyhow::Result;

fn setup(home: &IsolatedHome) -> Result<()> {
    write_daemon_config(home)?;
    let extensions = home.rho_home().join("extensions");
    fs::create_dir_all(&extensions)?;
    fs::write(
        extensions.join("build.star"),
        r#"extension(api="experimental-1",name="Build",version="0.1.0",description="Summarize build failures",settings=[
    setting(name="show_note",type="bool",default=True,description="Add a note after each build"),
    setting(name="format",type="string",default="short",choices=["short","full"],description="How much to show"),
    setting(name="lines",type="int",default=5,description="Lines to keep"),
])
"#,
    )?;
    let overrides = home.rho_home().join("extension-settings/user");
    fs::create_dir_all(&overrides)?;
    fs::write(
        overrides.join("build.toml"),
        "old_format='plain'\nlines='five'\n",
    )?;
    Ok(())
}

pub(super) const SCENARIO: Scenario = Scenario::new(
    "extension_settings",
    "Change and reset a disabled extension's settings without granting access",
    PtySize {
        rows: 36,
        cols: 100,
    },
    &[
        Step::WaitText {
            text: "Bypass ·",
            timeout: STARTUP,
        },
        Step::Phase("list"),
        Step::SubmitText("/extensions"),
        Step::WaitText {
            text: "Summarize build failures",
            timeout: SETTLE,
        },
        Step::Phase("actions"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "ACTIONS",
            timeout: SETTLE,
        },
        Step::Phase("settings"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Add a note after each build",
            timeout: SETTLE,
        },
        Step::AssertText("Unused settings (kept)"),
        Step::Phase("narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Phase("toggle"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "false",
            timeout: SETTLE,
        },
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        Step::Key(Key::Down),
        Step::WaitText {
            text: "How much to show",
            timeout: SETTLE,
        },
        Step::Phase("choose"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "\"full\"",
            timeout: SETTLE,
        },
        Step::Phase("selected"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Reset format",
            timeout: SETTLE,
        },
        Step::AssertText("\"full\""),
        Step::Phase("invalid"),
        Step::Key(Key::Down),
        Step::WaitText {
            text: "expected an integer",
            timeout: SETTLE,
        },
        Step::Phase("reset"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Enter edit",
            timeout: SETTLE,
        },
        Step::AssertTextGone("expected an integer"),
        Step::Phase("input"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Edit lines",
            timeout: SETTLE,
        },
        Step::Key(Key::Backspace),
        Step::TypeIntoField("12"),
        Step::Phase("saved"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Reset lines",
            timeout: SETTLE,
        },
        Step::AssertText("Current  12"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Add a note after each build",
            timeout: SETTLE,
        },
        Step::WaitTextGone {
            text: "Reset show_note",
            timeout: SETTLE,
        },
        Step::AssertText("Current  true"),
        Step::Phase("unused"),
        Step::Key(Key::End),
        Step::WaitText {
            text: "old_format",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "ACTIONS",
            timeout: SETTLE,
        },
        Step::AssertText("Turn on"),
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "EXTENSIONS",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "EXTENSIONS",
            timeout: SETTLE,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup)
.with_env(&[("OPENAI_API_KEY", "sk-test-matrix")]);
