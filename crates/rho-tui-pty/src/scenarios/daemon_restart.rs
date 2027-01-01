//! The daemon-hosted TUI keeps following its session across a daemon that
//! re-executes in place (#1713), as an upgrade or `rho daemon restart`
//! does.

use anyhow::{ensure, Result};

use super::{
    assert_helpers::{wait_for_composer, wait_for_turn_completion_after},
    daemon_config::{close_config, open_category},
    daemon_queue::queue,
    daemon_resume::write_daemon_config,
    model_prompts::{APPENDED, REPLACEMENT},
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
    "daemon_restart",
    "Restart the daemon under the TUI, which reconnects and takes the next prompt",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

/// The idle composer's placeholder; a running turn shows `Esc twice to stop`.
const IDLE_COMPOSER: &str = "Type a message";

/// Writes a file unless the turn runs in Plan mode.
const WRITE: &str =
    r#"fixture tools call {"tool":"write","arguments":{"path":"made","content":"x"}}"#;

// Covers: when the daemon restarts in place, the TUI attached to it
// reconnects without an error, keeps the conversation, and its next prompt
// runs in the restarted daemon, as does one sent just before the restart,
// once, and a message queued behind a setting that waits for the turn's end,
// with that setting, and `/config` still saves and applies a
// TUI setting, which the restarted daemon knows only once the TUI
// registers and reads its settings again; a TUI whose session had saved nothing yet,
// which the restarted daemon cannot reopen, goes on in a new session that
// keeps the settings the person changed, and one whose first prompt had not
// opened it yet opens it in the restarted daemon with them. That new session
// keeps the person's model when only the config's model has a broken prompt
// file, and says so when the kept model's file is the broken one.
// Owner: interactive TUI as a daemon client
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix")
        .with_env("XAI_API_KEY", "sk-test-matrix");
    let spawn = || -> Result<PtyHarness> {
        let mut harness = PtyHarness::spawn_named(&plan, SCENARIO.id)?;
        harness.enable_timing(runner.record_timing);
        if let Some(root) = &runner.artifact_root {
            harness.set_artifact_writer(ArtifactWriter::new(root));
        }
        Ok(harness)
    };
    let restart = || -> Result<()> {
        let restart = home
            .command(&runner.binary)
            .args(["daemon", "restart"])
            .output()?;
        // The error names the daemon's log, which goes with the sandbox.
        ensure!(
            restart.status.success(),
            "rho daemon restart failed: {}\ndaemon log:\n{}",
            String::from_utf8_lossy(&restart.stderr),
            home.daemon_log()
        );
        Ok(())
    };
    let mut harness = spawn()?;
    let result = (|| -> Result<()> {
        harness.set_phase("prompt");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("hello before restart")?;
        harness.wait_for_text("fixture response: hello before restart", STREAM)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;

        harness.set_phase("restart");
        restart()?;
        harness.wait_for_text("reconnected to rho daemon", STREAM)?;

        harness.set_phase("prompt_again");
        harness.submit_text("hello after restart")?;
        harness.wait_for_text("fixture response: hello after restart", STREAM)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        let screen = harness.screen().contents();
        ensure!(
            screen.contains("fixture response: hello before restart"),
            "the reconnected TUI lost the conversation before the restart"
        );
        ensure!(
            !screen.contains("could not"),
            "the TUI showed an error across the restart:\n{screen}"
        );

        harness.set_phase("restart_before_the_turn_began");
        // The turn waits for a `config.toml` that someone goes on saving
        // until the daemon began to restart.
        let config = std::fs::read_to_string(&home.config_path)?;
        let restarts = || home.daemon_log().matches("rho daemon restarting").count();
        let before = restarts();
        harness.type_text("sent as it restarts")?;
        wait_for_composer(&mut harness, "sent as it restarts")?;
        harness.settle_plain_text_input();
        std::fs::write(&home.config_path, format!("{config}#"))?;
        harness.inject_key(&Key::Enter)?;
        std::thread::scope(|scope| -> Result<()> {
            let restarted = scope.spawn(restart);
            let mut edited = format!("{config}#");
            while restarts() == before && !restarted.is_finished() {
                edited.push('#');
                std::fs::write(&home.config_path, &edited)?;
                // timing-ok: how fast the editor saves; the log ends the loop.
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            restarted.join().expect("the restart does not panic")
        })?;
        harness.wait_for_text("fixture response: sent as it restarts", STREAM)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        let screen = harness.screen().contents();
        ensure!(
            screen.matches("sent as it restarts").count() == 2 && !screen.contains("could not"),
            "the message and its reply do not show once each:\n{screen}"
        );

        harness.set_phase("restart_with_a_setting_and_a_message_waiting");
        harness.submit_text("fixture gated reply")?;
        harness.wait_for_text("reply waiting for release", STREAM)?;
        harness.inject_key(&Key::Alt('m'))?;
        queue(&mut harness, 1, WRITE)?;
        restart()?;
        harness.wait_for_text("tools calls complete: 1", STREAM)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        harness.wait_for_text("Plan ·", SETTLE)?;
        ensure!(
            !home.workspace.join("made").exists(),
            "the queued message ran before Plan mode, which was chosen first:\n{}",
            harness.screen().debug_dump()
        );

        harness.set_phase("settings_after_restart");
        open_category(&mut harness, "display", "Zen mode")?;
        harness.type_into_field("editing")?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("Editing mode · Type to search", SETTLE)?;
        harness.type_into_field("vim")?;
        harness.inject_key(&Key::Enter)?;
        close_config(&mut harness)?;
        // Only the restarted daemon's change notification applies it.
        harness.wait_for_text("INSERT", SETTLE)?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the TUI exited with code {code}");

        // A session the first prompt opens has nothing in the daemon to
        // lose: the prompt after the restart opens it there.
        harness = spawn()?;
        harness.set_phase("restart_before_the_first_prompt");
        harness.wait_for_text("Bypass ·", STARTUP)?;
        harness.submit_text("/permissions supervised")?;
        harness.wait_for_text("Supervised ·", SETTLE)?;
        restart()?;
        harness.submit_text("hello after a restart")?;
        harness.wait_for_text("fixture response: hello after a restart", STREAM)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        let screen = harness.screen().contents();
        ensure!(
            screen.contains("Supervised ·") && !screen.contains("could not"),
            "the first prompt after a restart lost a setting or failed:\n{screen}"
        );
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the TUI exited with code {code}");

        // `/context` opens the session, which saves nothing until prompted.
        harness = spawn()?;
        harness.set_phase("restart_unsaved");
        harness.wait_for_text("Bypass ·", STARTUP)?;
        harness.submit_text("/permissions supervised")?;
        harness.wait_for_text("Supervised ·", SETTLE)?;
        harness.submit_text("/context")?;
        harness.wait_for_text("System prompt", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        restart()?;
        harness.wait_for_text("(new session)", STREAM)?;
        let screen = harness.screen().contents();
        ensure!(
            screen.contains("Supervised ·") && !screen.contains("Bypass ·"),
            "the new session lost the permission mode set before the restart:\n{screen}"
        );
        harness.submit_text("hello in a new session")?;
        harness.wait_for_text("fixture response: hello in a new session", STREAM)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        let screen = harness.screen().contents();
        ensure!(
            !screen.contains("could not"),
            "the TUI showed an error across the restart:\n{screen}"
        );
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the TUI exited with code {code}");

        harness = spawn()?;
        harness.set_phase("restart_unsaved_with_a_broken_prompt_file");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("/model xai/grok-4.6")?;
        harness.wait_for_text("model switched to xai/grok-4.6", SETTLE)?;
        harness.submit_text("/context")?;
        harness.wait_for_text("System prompt", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        APPENDED.write_broken(&home.home)?;
        restart()?;
        harness.wait_for_text("(new session)", STREAM)?;
        let screen = harness.screen().contents();
        ensure!(
            screen.contains("grok-4.6") && !screen.contains("could not"),
            "the new session lost its model to the config's model's file:\n{screen}"
        );
        APPENDED.write(&home.home)?;
        REPLACEMENT.write_broken(&home.home)?;
        restart()?;
        harness.wait_for_text("could not keep xai/grok-4.6", STREAM)?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the TUI exited with code {code}");

        // One `/new` carried its model to opened on it, not on the config's.
        REPLACEMENT.write(&home.home)?;
        harness = spawn()?;
        harness.set_phase("restart_unsaved_on_a_carried_model");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("/model xai/grok-4.6")?;
        harness.wait_for_text("model switched to xai/grok-4.6", SETTLE)?;
        harness.submit_text("run on the picked model")?;
        // A running turn refuses `/new`, whose palette row also says "new session".
        let reply = "fixture response: run on the picked model";
        harness.wait_for_text(reply, STREAM)?;
        wait_for_turn_completion_after(&mut harness, reply)?;
        harness.submit_text("/new")?;
        harness.wait_for_text_gone(reply, SETTLE)?;
        harness.submit_text("/context")?;
        harness.wait_for_text("System prompt", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        REPLACEMENT.write_broken(&home.home)?;
        restart()?;
        harness.wait_for_text("could not keep xai/grok-4.6", STREAM)?;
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
