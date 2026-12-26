//! Trusting projects' hooks, from `/hooks` and `/config`.

use std::fs;

use anyhow::{ensure, Context, Result};

use super::{
    daemon_config::{close_config, open_category},
    DEFAULT_SIZE, SETTLE, STARTUP, STREAM,
};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "hooks_trust",
    "Trust projects' hooks from /hooks, only with the answer that says so, and stop in /config",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

const QUESTION: &str = "Trust projects' hooks?";
const TRUST_KEY: &str = "t trust hooks…";
const STOP_KEY: &str = "t stop trusting hooks";

/// What `config.toml` says of the setting.
fn saved(home: &IsolatedHome) -> Result<Option<bool>> {
    let text = fs::read_to_string(&home.config_path)?;
    Ok(text.lines().find_map(|line| {
        line.trim()
            .strip_prefix("trust_project_hooks = ")?
            .parse()
            .ok()
    }))
}

/// `Enter` as a held key repeats it, `presses` times.
fn hold_enter(harness: &mut PtyHarness, presses: usize) -> Result<()> {
    for _ in 0..presses {
        harness.inject_key(&Key::Enter)?;
    }
    Ok(())
}

fn write_project_hook(home: &IsolatedHome) -> Result<()> {
    let folder = home.workspace.join(".rho");
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("hooks.toml"),
        r#"version = 1

[[hook]]
id = "check"
on = "before_tool_use"
command = ["/bin/sh", "-c", "exit 0"]
timeout = "2s"
"#,
    )
    .context("failed to write the project's hooks.toml")
}

pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    super::daemon_resume::write_daemon_config(&home)?;
    write_project_hook(&home)?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let mut harness = PtyHarness::spawn_named(&plan, SCENARIO.id)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = drive(&home, &mut harness);

    if result.is_err() && harness.is_running() {
        let _ = harness.kill();
    }
    Ok(ScenarioOutcome {
        id: SCENARIO.id.into(),
        passed: result.is_ok(),
        message: result
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default(),
        timing: harness.timing().clone(),
        artifact_dir: runner.artifact_root.clone(),
    })
}

fn drive(home: &IsolatedHome, harness: &mut PtyHarness) -> Result<()> {
    harness.set_phase("hooks_are_off");
    harness.wait_for_text("gpt-5.5", STARTUP)?;
    harness.submit_text("hello first")?;
    harness.wait_for_text("fixture response: hello first", STREAM)?;
    harness.wait_for_text("Type a message", SETTLE)?;
    harness.submit_text("/hooks")?;
    harness.wait_for_text("project hooks are off", SETTLE)?;

    harness.set_phase("paste_and_enter_say_no");
    harness.inject_key(&Key::Char('t'))?;
    harness.wait_for_text(QUESTION, SETTLE)?;
    harness.paste("t\nTrust hooks\n")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text(TRUST_KEY, SETTLE)?;

    harness.set_phase("trust");
    harness.inject_key(&Key::Char('t'))?;
    harness.wait_for_text(QUESTION, SETTLE)?;
    ensure!(
        saved(home)?.is_none(),
        "a paste or Enter alone answered the question"
    );
    harness.inject_key(&Key::Down)?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text(STOP_KEY, SETTLE)?;
    harness.wait_for_text("project hooks are off in this session", SETTLE)?;
    ensure!(saved(home)? == Some(true), "the answer was not saved");
    harness.inject_key(&Key::Esc)?;
    harness.wait_for_text("Type a message", SETTLE)?;

    harness.set_phase("a_new_session_loads_them");
    harness.submit_text("/new")?;
    harness.wait_for_text_gone("fixture response: hello first", SETTLE)?;
    harness.submit_text("hello again")?;
    harness.wait_for_text("fixture response: hello again", STREAM)?;
    harness.wait_for_text("Type a message", SETTLE)?;
    harness.submit_text("/hooks")?;
    harness.wait_for_text(STOP_KEY, SETTLE)?;
    harness.assert_screen_contains("/bin/sh")?;
    ensure!(
        !harness.screen().contains_text("project hooks are off"),
        "the new session did not load the project's hooks:\n{}",
        harness.screen().contents()
    );
    harness.inject_key(&Key::Esc)?;
    harness.wait_for_text("Type a message", SETTLE)?;

    harness.set_phase("config_stops_without_asking");
    open_category(harness, "delegation", "Subagents")?;
    harness.type_into_field("trust projects")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("trust projects' hooks: off", SETTLE)?;
    ensure!(saved(home)? == Some(false), "off was not saved");

    harness.set_phase("a_held_enter_never_trusts");
    // The row changes with the daemon's notification, not with the answer.
    harness.wait_for_text("Enter trust hooks…", SETTLE)?;
    // Each pair opens the question and answers no.
    hold_enter(harness, 7)?;
    harness.wait_for_text(QUESTION, SETTLE)?;
    harness.inject_key(&Key::Esc)?;
    harness.wait_for_text_gone(QUESTION, SETTLE)?;
    close_config(harness)?;
    let code = harness.quit_with_exit_command()?;
    ensure!(code == 0, "the session exited with code {code}");
    ensure!(saved(home)? == Some(false), "a held Enter trusted hooks");
    Ok(())
}
