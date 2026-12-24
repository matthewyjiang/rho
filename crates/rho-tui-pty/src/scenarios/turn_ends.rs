//! Say how each turn ended, and say it again once the session reopens.

use anyhow::{ensure, Result};

use super::{config, daemon_resume::write_daemon_config, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "turn_ends",
    "Say how a cut, refused, failed and stopped turn ended, and reopen the last",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

// Covers: a reply that was cut off, refused, failed or stopped must not look
// finished; Up brings a failed turn's prompt back; and a stopped reply still
// says so once its session opens again.
// Owner: interactive TUI
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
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
    let mut harness = spawn(&plan)?;
    let result = (|| -> Result<()> {
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.set_phase("cut_off");
        harness.submit_text("fixture token limit")?;
        harness.wait_for_text("· token limit", STREAM)?;

        harness.set_phase("refused");
        harness.submit_text("fixture refusal")?;
        harness.wait_for_text(" · content filter", STREAM)?;

        harness.set_phase("failed");
        harness.submit_text("fixture provider diagnostic")?;
        harness.wait_for_text("↑ to try again", STREAM)?;
        harness.inject_key(&Key::Up)?;
        harness.wait_for_text("> fixture provider diagnostic", SETTLE)?;
        harness.inject_key(&Key::Ctrl('c'))?;
        harness.wait_for_text("Type a message", SETTLE)?;

        harness.set_phase("stopped");
        harness.submit_text("fixture delay")?;
        harness.wait_for_text("partial assistant before cancellation", STREAM)?;
        harness.inject_key(&Key::Esc)?;
        // The cut-off turn's row may still show, which ends in its reason.
        harness.wait_for_screen("the stopped turn's row", STREAM, |screen| {
            screen
                .rows_text()
                .iter()
                .any(|row| row.trim().starts_with("Stopped after ") && !row.contains('·'))
        })?;
        harness.wait_for_text("Type a message", SETTLE)?;
        let (session_id, _) = config::find_latest_session(&home)?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "session exited with code {code}");

        harness = spawn(&plan.clone().with_arg("--resume").with_arg(&session_id))?;
        harness.set_phase("reopened");
        harness.wait_for_screen("the stopped reply, marked", STREAM, |screen| {
            let rows = screen.rows_text();
            let at = |text: &str| rows.iter().position(|row| row.trim() == text);
            matches!(
                (at("partial assistant before cancellation"), at("Stopped")),
                (Some(reply), Some(end)) if reply < end
            )
        })?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "reopened session exited with code {code}");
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
