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
    setting(name="prefix",type="string",default="Build",description="Start notes with this text"),
])
"#,
    )?;
    let overrides = home.rho_home().join("state/extensions/user/build");
    fs::create_dir_all(&overrides)?;
    fs::write(
        overrides.join("settings.toml"),
        "old_format='plain'\nlines='many'\nprefix=\"x\\t\"\n",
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
            text: "Current  off",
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
            text: "full",
            timeout: SETTLE,
        },
        Step::AssertText("How much to show"),
        Step::Phase("selected"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Current  full",
            timeout: SETTLE,
        },
        Step::Phase("default"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Default (short)",
            timeout: SETTLE,
        },
        Step::Phase("default-narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Key(Key::Up),
        Step::Phase("reset"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Current  short",
            timeout: SETTLE,
        },
        Step::Phase("invalid-narrow"),
        Step::Key(Key::Down),
        Step::WaitText {
            text: "whole number",
            timeout: SETTLE,
        },
        Step::Phase("invalid"),
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        Step::AssertText("is \"many\", needs a whole number"),
        Step::Phase("input"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "edit lines",
            timeout: SETTLE,
        },
        Step::AssertText("Lines to keep"),
        Step::AssertText("empty uses default (5)"),
        Step::Key(Key::Backspace),
        Step::TypeIntoField("12"),
        Step::Phase("input-narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Phase("saved"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Current  12",
            timeout: SETTLE,
        },
        Step::AssertTextGone("invalid"),
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "edit lines",
            timeout: SETTLE,
        },
        Step::Key(Key::Backspace),
        Step::Key(Key::Backspace),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Current  5",
            timeout: SETTLE,
        },
        Step::AssertText("old_format"),
        Step::Phase("replace_control"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "edit prefix · Enter save",
            timeout: SETTLE,
        },
        Step::Key(Key::Backspace),
        Step::Key(Key::Backspace),
        Step::TypeIntoField("Done"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Current  Done",
            timeout: SETTLE,
        },
        Step::Phase("close"),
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
