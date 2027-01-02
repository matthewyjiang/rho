//! Commands that ask a daemon session about itself or widen its scope:
//! `/add-dir`, `/remove-dir`, `/context`, and `/hooks`.

use anyhow::{ensure, Context, Result};

use super::{config, daemon_resume::write_daemon_config, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "daemon_session_reports",
    "Add a directory to a daemon session, remove another, and read its context and hooks reports",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

// Covers: `/add-dir` widens the daemon's session, not only this screen: a
// TUI that reopens the session lists the directory, and no longer one from
// `--add-dir` that `/remove-dir` took out before the daemon restarted under
// the TUI that launched with it; `/context` and `/hooks`
// open on what the daemon reports for the session it owns.
// Owner: interactive TUI as a daemon client
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let extra = home
        .workspace
        .parent()
        .context("the workspace has a parent")?
        .join("shared-notes");
    let removed = extra.with_file_name("old-notes");
    std::fs::create_dir(&extra)?;
    std::fs::create_dir(&removed)?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let spawn = |plan: &RhoLaunchPlan| -> Result<PtyHarness> {
        let mut harness = PtyHarness::spawn_named(plan, SCENARIO.id)?;
        harness.enable_timing(runner.record_timing);
        if let Some(root) = &runner.artifact_root {
            harness.set_artifact_writer(ArtifactWriter::new(root));
        }
        Ok(harness)
    };
    let mut harness = spawn(
        &plan
            .clone()
            .with_arg("--add-dir")
            .with_arg(removed.display().to_string()),
    )?;
    let result = (|| -> Result<()> {
        harness.set_phase("add_directory");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("hello first")?;
        harness.wait_for_text("fixture response: hello first", STREAM)?;
        harness.wait_for_text("Type a message", SETTLE)?;
        harness.submit_text(&format!("/add-dir {}", extra.display()))?;
        harness.wait_for_text("added directory", SETTLE)?;

        harness.set_phase("remove_directory");
        harness.submit_text(&format!("/remove-dir {}", removed.display()))?;
        harness.wait_for_text("removed directory", SETTLE)?;
        let restart = home
            .command(&runner.binary)
            .args(["daemon", "restart"])
            .output()?;
        ensure!(
            restart.status.success(),
            "rho daemon restart failed: {}\ndaemon log:\n{}",
            String::from_utf8_lossy(&restart.stderr),
            home.daemon_log()
        );
        harness.wait_for_text("reconnected to rho daemon", STREAM)?;

        harness.set_phase("context_report");
        harness.submit_text("/context")?;
        harness.wait_for_text("System prompt", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text("Type a message", SETTLE)?;

        harness.set_phase("hooks_report");
        harness.submit_text("/hooks")?;
        harness.wait_for_text("no hooks files found", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text("Type a message", SETTLE)?;

        harness.set_phase("unreadable_hooks_file");
        let hooks_file = home.home.join(".rho/hooks.toml");
        std::fs::write(&hooks_file, "version = 1\nbogus = 2\n")?;
        harness.submit_text("/hooks")?;
        harness.wait_for_text("could not load", SETTLE)?;
        let screen = harness.screen().contents();
        ensure!(
            !screen.contains("no hooks files found"),
            "/hooks calls the file it could not read not found:\n{screen}"
        );
        // Opened again on the same file, the transcript does not repeat it.
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text("Type a message", SETTLE)?;
        harness.submit_text("/hooks")?;
        harness.wait_for_text("could not load", SETTLE)?;
        // The session opens again below, which a broken file would refuse.
        std::fs::remove_file(&hooks_file)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text("Type a message", SETTLE)?;
        let screen = harness.screen().contents();
        ensure!(
            screen.matches("could not reload hooks").count() == 1,
            "/hooks repeats why it could not reload:\n{screen}"
        );
        let (session_id, _) = config::find_latest_session(&home)?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the session exited with code {code}");

        harness = spawn(&plan.clone().with_arg("--resume").with_arg(&session_id))?;
        harness.set_phase("resume_keeps_the_directory");
        harness.wait_for_text("fixture response: hello first", STREAM)?;
        harness.submit_text("/add-dir")?;
        // The replayed rows name the directories too: the listing must.
        harness.wait_for_screen("the listing", SETTLE, |screen| {
            let text: String = screen.contents().split_whitespace().collect();
            text.contains("usage:/add-dir")
        })?;
        let screen = harness.screen().contents();
        let (_, listed) = screen
            .rsplit_once("added directories:")
            .context("the listing shows")?;
        // A long path wraps anywhere.
        let listed: String = listed.split_whitespace().collect();
        ensure!(
            listed.contains("shared-notes") && !listed.contains("old-notes"),
            "the reopened session does not list just the directory it kept:\n{screen}"
        );
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the resumed session exited with code {code}");
        Ok(())
    })();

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
