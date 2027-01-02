use std::fs;

use anyhow::{ensure, Context, Result};

use super::{extension_install, SETTLE, STARTUP};
use crate::{
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, Step},
    PtySize,
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "extension_update",
    "Review permissions before updating a managed extension and protect local edits",
    PtySize {
        rows: 36,
        cols: 100,
    },
    &[
        Step::WaitText {
            text: "Bypass ·",
            timeout: STARTUP,
        },
        Step::Custom(update),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(extension_install::setup)
.with_env(&[("OPENAI_API_KEY", "sk-test-matrix")]);

fn check_update(h: &mut PtyHarness) -> Result<()> {
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("ACTIONS", SETTLE)?;
    h.inject_key(&Key::Down)?;
    h.inject_key(&Key::Enter)
}

fn confirm(h: &mut PtyHarness) -> Result<()> {
    h.inject_key(&Key::Down)?;
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("EXTENSIONS", SETTLE)
}

fn update(h: &mut PtyHarness) -> Result<()> {
    let cwd = h.working_directory().context("missing workspace")?;
    let source = cwd.join("build.star");
    let installed = cwd.join(".rho/extensions/build.star");
    let original = fs::read_to_string(&source)?;
    h.set_phase("installed");
    h.submit_text("/extensions")?;
    h.wait_for_text("Add extension…", SETTLE)?;
    h.inject_key(&Key::End)?;
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("Add: rtk", SETTLE)?;
    h.type_into_field("./build.star")?;
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("Only this project", SETTLE)?;
    h.inject_key(&Key::Down)?;
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("Add build?", SETTLE)?;
    confirm(h)?;

    h.set_phase("permissions-changed");
    let next = r#"extension(api="experimental-1",name="Build",version="0.2.0",description="Summarize build failures",runs=["make"],writes=["~/logs"])"#;
    fs::write(&source, next)?;
    check_update(h)?;
    h.wait_for_text("Update build?", SETTLE)?;
    h.assert_screen_contains("make")?;
    h.assert_screen_contains("(was: cargo)")?;
    h.assert_screen_contains("~/logs")?;
    h.assert_screen_contains("(was: nothing)")?;
    h.set_phase("permissions-changed-narrow");
    h.resize_and_wait_repaint(36, 44)?;
    h.assert_screen_contains("(was: cargo)")?;

    h.set_phase("cancel");
    h.resize_and_wait_repaint(36, 100)?;
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("ACTIONS", SETTLE)?;
    ensure!(
        fs::read_to_string(&installed)? == original,
        "default Enter changed the copy"
    );
    h.set_phase("updated");
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("Update build?", SETTLE)?;
    confirm(h)?;
    h.assert_screen_contains("0.2.0")?;
    h.assert_screen_contains("off")?;

    h.set_phase("permissions-unchanged");
    let latest = next.replace("0.2.0", "0.3.0");
    fs::write(&source, &latest)?;
    check_update(h)?;
    h.wait_for_text("Permissions unchanged", SETTLE)?;
    h.set_phase("up-to-date");
    confirm(h)?;
    check_update(h)?;
    h.wait_for_text("up to date", SETTLE)?;

    h.set_phase("failed-check");
    let moved = source.with_extension("moved");
    fs::rename(&source, &moved)?;
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("Could not check for updates", SETTLE)?;
    h.assert_screen_contains("ACTIONS")?;
    h.assert_screen_lacks("up to date")?;
    fs::rename(&moved, &source)?;

    h.set_phase("enabled-permissions-changed");
    h.inject_key(&Key::Up)?;
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("Turn on build?", SETTLE)?;
    confirm(h)?;
    fs::write(
        &source,
        latest.replace("0.3.0", "0.4.0").replace("make", "cargo"),
    )?;
    check_update(h)?;
    h.wait_for_text("Update build?", SETTLE)?;
    h.assert_screen_contains("(was: make)")?;
    h.assert_screen_contains("Stays on")?;
    h.assert_screen_contains("sandboxed")?;

    h.set_phase("locally-edited");
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("ACTIONS", SETTLE)?;
    let edited = format!("{latest}\n# local edit\n");
    fs::write(&installed, &edited)?;
    h.inject_key(&Key::Enter)?;
    h.wait_for_text("Local edits prevent this update", SETTLE)?;
    h.assert_screen_contains("ACTIONS")?;
    h.assert_screen_contains("You edited this copy")?;
    h.assert_screen_contains("To get the new version")?;
    ensure!(fs::read_to_string(installed)? == edited, "local edit lost");
    h.set_phase("back");
    h.inject_key(&Key::Esc)?;
    h.wait_for_text("EXTENSIONS", SETTLE)?;
    Ok(())
}
