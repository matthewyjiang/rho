//! The TUI's session goes on after `rho daemon stop`: by itself once a
//! daemon runs again, or with the next message, which starts one.

use anyhow::{ensure, Result};

use super::{
    assert_helpers::{saved_session_with_text, wait_for_composer, wait_for_turn_completion_after},
    daemon_resume::write_daemon_config,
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
    "daemon_stop",
    "Stop the daemon under two TUIs, which go on once one runs again",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

const STOPPED: &str = "the rho daemon stopped";
const MODEL: &str = "gpt-5.5";

// Covers: a TUI whose daemon was stopped keeps its transcript and draft and
// leaves the daemon stopped; it follows its session again once another
// process starts one, and its next message starts one itself and runs once,
// also after an approval's turn was cut. A second TUI on the session comes
// back with it. A message the model took before a stop or a restart is not sent again. A
// message to a `--no-save` session, whose conversation went
// with the daemon, is not sent without it.
// Owner: interactive TUI as a daemon client
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let plan = || {
        RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE)
            .with_env("OPENAI_API_KEY", "sk-test-matrix")
    };
    let spawn = |plan: RhoLaunchPlan| -> Result<PtyHarness> {
        let mut harness = PtyHarness::spawn_named(&plan, SCENARIO.id)?;
        harness.enable_timing(runner.record_timing);
        if let Some(root) = &runner.artifact_root {
            harness.set_artifact_writer(ArtifactWriter::new(root));
        }
        harness.wait_for_text(MODEL, STARTUP)?;
        Ok(harness)
    };
    let daemon = |command: &str| -> Result<std::process::Output> {
        Ok(home
            .command(&runner.binary)
            .args(["daemon", command])
            // The daemon it starts answers with the fixtures too.
            .env("RHO_TUI_TEST_MODE", "matrix")
            .env("RHO_TUI_FIXTURE_WORKSPACE", &home.workspace)
            .output()?)
    };
    let change = |command: &str| -> Result<()> {
        let changed = daemon(command)?;
        ensure!(
            changed.status.success(),
            "rho daemon {command} failed: {}\ndaemon log:\n{}",
            String::from_utf8_lossy(&changed.stderr),
            home.daemon_log()
        );
        Ok(())
    };

    let mut harness = spawn(plan())?;
    let result = (|| -> Result<()> {
        harness.set_phase("stop");
        harness.submit_text("hello before the stop")?;
        wait_for_turn_completion_after(&mut harness, "fixture response: hello before the stop")?;
        let session = saved_session_with_text(&harness, "hello before the stop")?;
        let mut second = spawn(plan().with_arg("--resume").with_arg(&session))?;
        second.wait_for_text("fixture response: hello before the stop", STREAM)?;
        harness.type_text("kept draft")?;
        wait_for_composer(&mut harness, "kept draft")?;
        change("stop")?;
        harness.wait_for_text(STOPPED, STREAM)?;
        second.wait_for_text(STOPPED, STREAM)?;
        ensure!(
            harness
                .screen()
                .contents()
                .contains("fixture response: hello before the stop"),
            "the stopped session lost its transcript"
        );

        harness.set_phase("started_again");
        change("start")?;
        harness.wait_for_text_gone(STOPPED, STREAM)?;
        second.wait_for_text_gone(STOPPED, STREAM)?;
        wait_for_composer(&mut harness, "kept draft")?;
        harness.inject_key(&Key::Enter)?;
        wait_for_turn_completion_after(&mut harness, "fixture response: kept draft")?;
        second.wait_for_text("fixture response: kept draft", STREAM)?;

        harness.set_phase("send_while_stopped");
        change("stop")?;
        harness.wait_for_text(STOPPED, STREAM)?;
        second.wait_for_text(STOPPED, STREAM)?;
        ensure!(
            !daemon("status")?.status.success(),
            "a TUI started the daemon by itself"
        );
        harness.submit_text("wake it")?;
        wait_for_turn_completion_after(&mut harness, "fixture response: wake it")?;
        second.wait_for_text("fixture response: wake it", STREAM)?;
        let sent = harness.screen().contents().matches("wake it").count();
        ensure!(sent == 2, "the prompt and its reply show {sent} times");
        let code = second.quit_with_exit_command()?;
        ensure!(code == 0, "the second TUI exited with code {code}");

        harness.set_phase("cut_at_an_approval");
        harness.submit_text("/permissions supervised")?;
        harness.wait_for_text("Supervised ·", SETTLE)?;
        harness.submit_text("fixture tool")?;
        harness.wait_for_text("Allow once", STREAM)?;
        change("stop")?;
        harness.wait_for_text(STOPPED, STREAM)?;
        harness.wait_for_text("Stopped after", SETTLE)?;
        harness.submit_text("after the cut")?;
        wait_for_turn_completion_after(&mut harness, "fixture response: after the cut")?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the TUI exited with code {code}");

        for command in ["stop", "restart"] {
            harness = spawn(plan())?;
            harness.set_phase("cut_after_the_model_took_a_message");
            harness.submit_text("fixture mid-turn steer then cancel")?;
            harness.wait_for_text("waiting for mid-turn steer", STREAM)?;
            let taken = format!("taken before the {command}");
            harness.submit_text(&taken)?;
            harness.wait_for_text("delivered", STREAM)?;
            change(command)?;
            if command == "stop" {
                harness.wait_for_text(STOPPED, STREAM)?;
            } else {
                // The turn goes on in the restarted daemon.
                wait_for_turn_completion_after(&mut harness, "fixture response")?;
            }
            harness.submit_text("after the taken one")?;
            wait_for_turn_completion_after(&mut harness, "fixture response: after the taken one")?;
            saved_session_with_text(&harness, &taken)?;
            let shown = harness.screen().contents().matches(&taken).count();
            ensure!(shown <= 1, "the message the model took shows {shown} times");
            let code = harness.quit_with_exit_command()?;
            ensure!(code == 0, "the TUI exited with code {code}");
        }

        harness = spawn(plan().with_arg("--no-save"))?;
        harness.set_phase("unsaved");
        harness.submit_text("private hello")?;
        wait_for_turn_completion_after(&mut harness, "fixture response: private hello")?;
        change("stop")?;
        harness.wait_for_text(STOPPED, STREAM)?;
        harness.submit_text("private again")?;
        harness.wait_for_text("conversation was not saved", STREAM)?;
        wait_for_composer(&mut harness, "private again")?;
        harness.inject_key(&Key::Enter)?;
        wait_for_turn_completion_after(&mut harness, "fixture response: private again")?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the TUI exited with code {code}");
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
