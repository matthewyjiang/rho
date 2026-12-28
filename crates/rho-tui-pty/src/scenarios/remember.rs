//! Standing instructions are appended locally, without starting an assistant turn.

use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};

use super::{daemon_resume::write_daemon_config, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner, Step},
    PtyHarness,
};

pub(super) const REMEMBER_SCENARIO: Scenario = Scenario::new(
    "remember_instruction",
    "Append project and global instructions without a model turn",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("project_instruction"),
        Step::SubmitText("/remember use max jobs 8"),
        Step::WaitText {
            text: "remembered in",
            timeout: SETTLE,
        },
        Step::Custom(assert_first_instruction),
        Step::Phase("append_instruction"),
        Step::SubmitText("/remember   keep changes focused  "),
        // Both writes have the same notice. Wait for the durable file content,
        // not the earlier notice or a transient usage toast.
        Step::Custom(assert_appended_instructions),
        Step::Phase("global_instruction"),
        Step::SubmitText("/remember global be concise"),
        Step::WaitText {
            text: "remembered in ~/.rho/AGENTS.md",
            timeout: SETTLE,
        },
        Step::Custom(assert_global_instruction),
        Step::Phase("live_session_context"),
        Step::SubmitText("fixture remembered context"),
        Step::WaitText {
            text: "remembered context present",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);

pub(super) const REFUSED_SCENARIO: Scenario = Scenario::new(
    "remember_refused",
    "Refuse to remember in a folder of worktrees, where another folder's AGENTS.md applies",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

/// Works in a folder of rho's worktree directory that is no worktree itself,
/// as one rho made for a folder of several repositories.
pub(super) fn run_refused(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let folder = home.rho_home().join("worktrees/shop-1a2b3c4d");
    std::fs::create_dir_all(&folder)?;
    let mut plan = RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    plan.cwd.clone_from(&folder);
    let mut harness = PtyHarness::spawn_named(&plan, REFUSED_SCENARIO.id)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = (|| -> Result<()> {
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("/remember use max jobs 8")?;
        harness.wait_for_text("could not remember instruction", SETTLE)?;
        harness.submit_text("/remember global be concise")?;
        harness.wait_for_text("remembered in ~/.rho/AGENTS.md", SETTLE)?;
        ensure!(
            std::fs::read_dir(&folder)?.next().is_none(),
            "/remember wrote in the folder of worktrees"
        );
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the session exited with code {code}");
        Ok(())
    })();
    if result.is_err() && harness.is_running() {
        let _ = harness.kill();
    }
    Ok(ScenarioOutcome {
        id: REFUSED_SCENARIO.id.into(),
        passed: result.is_ok(),
        message: result
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default(),
        timing: harness.timing().clone(),
        artifact_dir: runner.artifact_root.clone(),
    })
}

fn assert_first_instruction(harness: &mut PtyHarness) -> Result<()> {
    let workspace = harness.working_directory().context("missing workspace")?;
    let contents = std::fs::read_to_string(workspace.join("AGENTS.md"))?;
    ensure!(
        contents == "- use max jobs 8\n",
        "unexpected new AGENTS.md: {contents:?}"
    );
    ensure!(
        !harness.screen().contains_text("fixture response:"),
        "/remember started a model turn"
    );
    Ok(())
}

fn assert_appended_instructions(harness: &mut PtyHarness) -> Result<()> {
    let path = harness
        .working_directory()
        .context("missing workspace")?
        .join("AGENTS.md");
    let deadline = Instant::now() + SETTLE.duration;
    loop {
        // Pump PTY output while waiting for the file write.
        harness.pump(Duration::from_millis(25));
        let contents = std::fs::read_to_string(&path)?;
        if contents == "- use max jobs 8\n- keep changes focused\n" {
            return Ok(());
        }
        ensure!(
            harness.is_running() && Instant::now() < deadline,
            "AGENTS.md append did not finish within {:?}: {contents:?}",
            SETTLE.duration
        );
    }
}

fn assert_global_instruction(harness: &mut PtyHarness) -> Result<()> {
    let root = harness
        .working_directory()
        .and_then(std::path::Path::parent)
        .context("matrix workspace has no isolated home parent")?;
    let contents = std::fs::read_to_string(root.join("home/.rho/AGENTS.md"))?;
    ensure!(
        contents == "- be concise\n",
        "unexpected global AGENTS.md: {contents:?}"
    );
    ensure!(
        !harness.screen().contains_text("fixture response:"),
        "/remember started a model turn"
    );
    Ok(())
}
