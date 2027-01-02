use std::fs;

use super::{daemon_resume::write_daemon_config, SETTLE, STARTUP};
use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, Step},
    PtySize,
};
use anyhow::{Context, Result};

const TRAIN: &str = r#"fixture tools call {"tool":"process","arguments":{"action":"start","command":"python train.py --device cuda"}}"#;
const FILE: &str = ".rho/extensions/build.star";
const SCRIPT: &str = r#"extension(api="experimental-1", name="Build", version="0.1.0", description="Summarize build failures", runs=["cargo"])
def guard_command(cmd):
    if "--device cuda" in cmd.text:
        return ask("Training takes the lab GPU. Is it free?")
"#;

fn setup(home: &IsolatedHome) -> Result<()> {
    write_daemon_config(home)?;
    fs::create_dir_all(home.workspace.join(".rho/extensions"))?;
    fs::write(home.workspace.join(FILE), SCRIPT)?;
    let dir = home.rho_home().join("extensions");
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("work.star"),
        r#"extension(api="experimental-1",name="Work forge",version="0.1.0",runs=["forge"],env=["WORK_TOKEN"],git_hosts={"git.example":{"name":"Work"}})
def branch(ask): return None
def summary(ask): return None
"#,
    )?;
    Ok(())
}

fn remove_guard(harness: &mut PtyHarness) -> Result<()> {
    fs::remove_file(
        harness
            .working_directory()
            .context("missing workspace")?
            .join(FILE),
    )?;
    Ok(())
}

fn edit(harness: &mut PtyHarness) -> Result<()> {
    let cwd = harness.working_directory().context("missing workspace")?;
    fs::write(cwd.join(FILE), SCRIPT.replace("cargo", "make"))?;
    Ok(())
}

pub(super) const SCENARIO: Scenario = Scenario::new(
    "extensions",
    "Review, decline, approve and revoke a changed project extension",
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
            text: "cargo",
            timeout: SETTLE,
        },
        Step::AssertText("Work forge"),
        Step::AssertText("Enter turn on"),
        Step::Phase("list-narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Phase("confirmation-narrow"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Turn on Build?",
            timeout: SETTLE,
        },
        Step::AssertText("Can run: cargo"),
        Step::AssertText("Can write to: nothing"),
        Step::Phase("confirmation"),
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        Step::Phase("decline"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Enter turn on",
            timeout: SETTLE,
        },
        Step::AssertText("off"),
        Step::Phase("approve"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Turn on Build?",
            timeout: SETTLE,
        },
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "extension Build is on",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "Can run",
            timeout: SETTLE,
        },
        Step::Phase("gpu-approval"),
        Step::SubmitText(TRAIN),
        Step::WaitText {
            text: "Build: Training takes the lab GPU. Is it free?",
            timeout: SETTLE,
        },
        Step::WaitText {
            text: "Enter confirm",
            timeout: SETTLE,
        },
        Step::AssertText("Allow for session"),
        Step::AssertText("→ Deny"),
        Step::Phase("deny-training"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Type a message",
            timeout: SETTLE,
        },
        Step::Phase("missing-guard"),
        Step::Custom(remove_guard),
        Step::SubmitText(TRAIN),
        Step::WaitText {
            text: "guard build is missing",
            timeout: SETTLE,
        },
        Step::WaitText {
            text: "Type a message",
            timeout: SETTLE,
        },
        Step::Custom(edit),
        Step::Phase("changed"),
        Step::SubmitText("/extensions"),
        Step::WaitText {
            text: "(was: cargo)",
            timeout: SETTLE,
        },
        Step::AssertText("make"),
        Step::Phase("changed-narrow"),
        Step::Resize { rows: 36, cols: 44 },
        Step::Phase("review-narrow"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Turn on the new version of Build?",
            timeout: SETTLE,
        },
        Step::AssertText("Can run: make (was: cargo)"),
        Step::Phase("review"),
        Step::Resize {
            rows: 36,
            cols: 100,
        },
        Step::Phase("revoke"),
        Step::Key(Key::Char('y')),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "extension Build is off",
            timeout: SETTLE,
        },
        Step::AssertTextGone("(was: cargo)"),
        Step::Phase("variables"),
        Step::Key(Key::Down),
        Step::WaitText {
            text: "git.example",
            timeout: SETTLE,
        },
        Step::AssertText("WORK_TOKEN"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Turn on Work forge?",
            timeout: SETTLE,
        },
        Step::AssertText("Passes to programs: WORK_TOKEN"),
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "Turn on Work forge?",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "Can run",
            timeout: SETTLE,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup)
.with_env(&[("OPENAI_API_KEY", "sk-test-matrix")]);
