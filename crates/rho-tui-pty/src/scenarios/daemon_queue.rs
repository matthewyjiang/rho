//! Messages sent during a turn wait in the daemon: every terminal lists
//! them, Stop holds them, and one can be taken back.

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
    "daemon_queue",
    "List queued messages in two terminals, hold them on Stop, and take the first back",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

pub(super) const RUNS_ON: &str = "After this turn";
pub(super) const HELD: &str = "Waiting for your next message";

/// Queues `text` as message `number`.
pub(super) fn queue(harness: &mut PtyHarness, number: usize, text: &str) -> Result<()> {
    harness.type_text(text)?;
    harness.wait_for_text(text, SETTLE)?;
    harness.settle_plain_text_input();
    harness.inject_key(&Key::AltEnter)?;
    harness.wait_for_text(&format!("{number}  {text}"), SETTLE)?;
    harness.wait_for_text(RUNS_ON, SETTLE)
}

/// Checks that the conversation's answers are to `messages`, in order: each
/// ran, and ran once.
pub(super) fn ensure_answers(harness: &PtyHarness, messages: &[&str]) -> Result<()> {
    let rows = harness.screen().rows_text();
    let answers: Vec<_> = rows
        .iter()
        .filter_map(|row| row.split_once("fixture response: "))
        .map(|(_, answer)| answer.trim())
        .collect();
    ensure!(
        answers == messages,
        "the messages ran as {answers:?}:\n{}",
        harness.screen().debug_dump()
    );
    Ok(())
}

/// Waits until the list under `header` has `messages`, in order, and
/// nothing else.
pub(super) fn wait_for_list(
    harness: &mut PtyHarness,
    header: &str,
    messages: &[&str],
) -> Result<()> {
    harness.wait_for_screen("the queued messages", SETTLE, |screen| {
        let rows = screen.rows_text();
        let Some(top) = rows.iter().position(|row| row.contains(header)) else {
            return false;
        };
        let listed = |number: usize, text: &str| {
            rows.get(top + number)
                .is_some_and(|row| row.contains(&format!("{number}  {text}")))
        };
        let next = messages.len() + 1;
        messages
            .iter()
            .enumerate()
            .all(|(index, text)| listed(index + 1, text))
            && !listed(next, "")
    })
}

// Covers: a message queued behind a setting that waits for the turn's end
// never reaches the daemon meanwhile; a second terminal shows another list;
// Stop drops the messages, sends them, or adds one to what was typed; the
// first one taken back and sent runs after the others, twice, or takes the
// place of what was typed; a removed one runs, or its text is gone for good.
// Owner: interactive TUI as a daemon client
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let mut harness = PtyHarness::spawn_named(&plan, SCENARIO.id)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = (|| -> Result<()> {
        harness.set_phase("queue_behind_a_waiting_setting");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("fixture gated reply")?;
        harness.wait_for_text("reply waiting for release", STREAM)?;
        harness.inject_key(&Key::Alt('m'))?;
        queue(&mut harness, 1, "hello first")?;
        queue(&mut harness, 2, "hello second")?;
        queue(&mut harness, 3, "hello third")?;

        harness.set_phase("a_second_terminal");
        let (session, _) = config::find_latest_session(&home)?;
        let resumed = plan.clone().with_arg("--resume").with_arg(&session);
        let mut second = PtyHarness::spawn_named(&resumed, SCENARIO.id)?;
        let all = ["hello first", "hello second", "hello third"];
        wait_for_list(&mut second, RUNS_ON, &all)?;

        harness.set_phase("remove_one_there");
        second.inject_key(&Key::Alt('q'))?;
        second.wait_for_text("Backspace remove", SETTLE)?;
        // The last one is selected.
        second.inject_key(&Key::Backspace)?;
        let left = ["hello first", "hello second"];
        wait_for_list(&mut second, RUNS_ON, &left)?;
        wait_for_list(&mut harness, RUNS_ON, &left)?;
        second.kill()?;

        // A removed message, or one a crash stopped, is easy to send again.
        harness.set_phase("recall_a_queued_message");
        harness.assert_screen_lacks("hello third")?;
        harness.inject_key(&Key::Up)?;
        harness.wait_for_text("hello third", SETTLE)?;
        harness.inject_key(&Key::Down)?;
        harness.wait_for_text_gone("hello third", SETTLE)?;

        // What is typed stays alone in the message box.
        harness.set_phase("stop");
        harness.type_text("typed before")?;
        harness.wait_for_text("typed before", SETTLE)?;
        harness.settle_plain_text_input();
        harness.inject_key(&Key::Esc)?;
        wait_for_list(&mut harness, HELD, &left)?;
        harness.wait_for_text("model interrupted", SETTLE)?;

        harness.set_phase("take_the_first_back");
        harness.inject_key(&Key::AltUp)?;
        wait_for_list(&mut harness, HELD, &["hello second"])?;
        harness.assert_screen_contains("hello first")?;
        harness.assert_screen_contains("typed before")?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("fixture response: hello second", STREAM)?;
        harness.wait_for_text_gone(HELD, SETTLE)?;
        ensure_answers(&harness, &["hello first", "hello second"])?;
        harness.assert_screen_lacks("hello third")?;
        harness.wait_for_text("Type a message", SETTLE)?;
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
