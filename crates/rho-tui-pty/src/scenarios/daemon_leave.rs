//! Leave a daemon session while its turn runs and find what was not sent on
//! return, also after a quit and a kill.

use std::time::{Duration, Instant};

use anyhow::{ensure, Result};

use super::{
    config, daemon_resume::write_daemon_config, fixture_release::release_fixture, DEFAULT_SIZE,
    SETTLE, STARTUP, STREAM,
};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "daemon_leave",
    "Leave a session mid-turn and find its queued message and draft on return",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

const RELEASE_REPLY: &str = ".rho-fixture-release-reply";

/// Starts a turn that runs until its reply is released.
fn start_gated_turn(harness: &mut PtyHarness) -> Result<()> {
    harness.submit_text("fixture gated reply")?;
    harness.wait_for_text("reply waiting for release", STREAM)
}

/// Queues `text` for after the turn.
fn queue(harness: &mut PtyHarness, text: &str) -> Result<()> {
    harness.type_text(text)?;
    queue_typed(harness, text)
}

/// Queues `text`, which the message box holds.
fn queue_typed(harness: &mut PtyHarness, text: &str) -> Result<()> {
    harness.wait_for_text(text, SETTLE)?;
    harness.settle_plain_text_input();
    harness.inject_key(&Key::AltEnter)?;
    harness.wait_for_text("pending input", SETTLE)
}

fn open_from_list(harness: &mut PtyHarness, filter: &str, working: bool) -> Result<()> {
    harness.inject_key(&Key::Ctrl('t'))?;
    harness.wait_for_text("Search  >", SETTLE)?;
    pick(harness, filter, working)
}

/// Opens the one session the open list shows for `filter`, whose row says
/// that a turn runs in it or not.
fn pick(harness: &mut PtyHarness, filter: &str, working: bool) -> Result<()> {
    harness.type_text(filter)?;
    harness.wait_for_screen("the one session the filter names", STREAM, |screen| {
        let rows = screen.rows_text();
        let selected: Vec<_> = rows.iter().filter(|row| row.contains('→')).collect();
        rows.iter()
            .any(|row| row.contains(&format!("Search  > {filter}")))
            && selected.len() == 1
            && selected[0].contains("→ working") == working
    })?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text_gone("Search  >", SETTLE)
}

/// Kills the TUI once `draft` is on disk, as a crash would.
fn kill_once_saved(harness: &mut PtyHarness, home: &IsolatedHome, draft: &str) -> Result<()> {
    let files = ["tui-drafts.sqlite3", "tui-drafts.sqlite3-wal"];
    let saved = || {
        files.iter().any(|file| {
            std::fs::read(home.rho_home().join(file)).is_ok_and(|bytes| {
                bytes
                    .windows(draft.len())
                    .any(|window| window == draft.as_bytes())
            })
        })
    };
    let started = Instant::now();
    while !saved() {
        ensure!(
            started.elapsed() < Duration::from_secs(15),
            "the draft {draft:?} never reached the disk"
        );
        harness.poll(Duration::from_millis(20));
    }
    harness.kill()
}

// Covers: `/new`, its key, `/resume` and the list of sessions leave a session
// whose turn runs; a message queued there and one the turn has not read come
// back above the message box, in order, and are not sent as well, while one the
// model took is sent and does not come back; a draft comes back after the TUI
// is killed, a new session's in its folder and a saved one's in that session
// alone; a queue comes back as the draft after a quit, whose exit message
// says so; and leaving with a message queued here and one unsent in the list
// says both.
// Owner: interactive TUI as a daemon client
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    std::fs::write(
        &home.tui_path,
        "[keybindings]\nreset_conversation = \"alt+n\"\n",
    )?;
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
        harness.set_phase("kill_with_a_new_sessions_draft");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.type_text("folder words")?;
        kill_once_saved(&mut harness, &home, "folder words")?;

        harness = spawn(&plan)?;
        harness.set_phase("leave_with_messages_waiting");
        harness.wait_for_text("folder words", STARTUP)?;
        harness.inject_key(&Key::Ctrl('c'))?;
        harness.wait_for_text_gone("folder words", SETTLE)?;
        start_gated_turn(&mut harness)?;
        let (first, _) = config::find_latest_session(&home)?;
        harness.submit_text("hello unread")?;
        harness.wait_for_text("pending input", SETTLE)?;
        queue(&mut harness, "hello queued")?;
        harness.submit_text("/new")?;
        harness.wait_for_text("2 queued messages kept as draft", SETTLE)?;
        harness.wait_for_text_gone("reply waiting for release", SETTLE)?;
        harness.wait_for_text_gone("hello queued", SETTLE)?;
        harness.submit_text("hello elsewhere")?;
        harness.wait_for_text("fixture response: hello elsewhere", STREAM)?;
        harness.wait_for_text("Type a message", SETTLE)?;

        harness.set_phase("return_to_the_waiting_messages");
        release_fixture(&mut harness, RELEASE_REPLY)?;
        harness.submit_text(&format!("/resume {first}"))?;
        harness.wait_for_text("hello queued", STREAM)?;
        harness.wait_for_text_gone("Working", STREAM)?;
        let rows = harness.screen().rows_text();
        let waiting: Vec<_> = rows
            .iter()
            .filter_map(|row| {
                ["hello unread", "hello queued"]
                    .into_iter()
                    .find(|text| row.contains(text))
            })
            .collect();
        ensure!(
            waiting == ["hello unread", "hello queued"],
            "the messages came back as {waiting:?}"
        );
        harness.inject_key(&Key::Ctrl('c'))?;
        harness.wait_for_text_gone("hello queued", SETTLE)?;

        harness.set_phase("leave_with_a_message_the_model_took");
        harness.submit_text("fixture mid-turn steer")?;
        harness.wait_for_text("waiting for mid-turn steer", STREAM)?;
        harness.submit_text("hello taken")?;
        harness.wait_for_text("delivered", STREAM)?;
        harness.submit_text("/new")?;
        harness.wait_for_text_gone("hello taken", SETTLE)?;
        harness.submit_text(&format!("/resume {first}"))?;
        // Only an empty message box shows its hint.
        harness.wait_for_text("fixture response: hello taken", STREAM)?;
        harness.wait_for_text("Type a message", SETTLE)?;

        harness.set_phase("kill_with_a_saved_sessions_draft");
        harness.type_text("session words")?;
        kill_once_saved(&mut harness, &home, "session words")?;
        harness = spawn(&plan)?;
        harness.wait_for_text("Type a message", STARTUP)?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the new session exited with code {code}");

        let resumed = plan.clone().with_arg("--resume").with_arg(&first);
        harness = spawn(&resumed)?;
        harness.wait_for_text("session words", STARTUP)?;
        harness.inject_key(&Key::Ctrl('c'))?;
        harness.wait_for_text_gone("session words", SETTLE)?;

        harness.set_phase("leave_from_the_list_with_text_typed");
        start_gated_turn(&mut harness)?;
        harness.type_text("hello later")?;
        harness.wait_for_text("hello later", SETTLE)?;
        open_from_list(&mut harness, "elsewhere", /*working*/ false)?;
        harness.wait_for_text("fixture response: hello elsewhere", STREAM)?;
        harness.wait_for_text_gone("hello later", SETTLE)?;
        open_from_list(&mut harness, "gated", /*working*/ true)?;
        harness.wait_for_text("hello later", SETTLE)?;
        harness.inject_key(&Key::Alt('n'))?;
        harness.wait_for_text_gone("hello later", SETTLE)?;
        open_from_list(&mut harness, "gated", /*working*/ true)?;

        harness.set_phase("quit_with_a_message_queued");
        queue_typed(&mut harness, "hello later")?;
        // Unlike quit_with_exit_command, do not send Esc: it cancels a turn.
        harness.submit_text("/exit")?;
        let code = harness.wait_for_exit(STARTUP)?;
        ensure!(code == 0, "the busy session exited with code {code}");
        harness.assert_raw_contains(b"1 queued message kept as draft")?;
        release_fixture(&mut harness, RELEASE_REPLY)?;
        harness = spawn(&resumed)?;
        harness.wait_for_text("hello later", STREAM)?;
        harness.wait_for_text_gone("fixture response: hello later", SETTLE)?;

        harness.set_phase("leave_with_a_message_queued_and_one_unsent_in_the_list");
        harness.inject_key(&Key::Ctrl('c'))?;
        // The turn before is over, and shows why it waited.
        harness.wait_for_text("Type a message", STREAM)?;
        start_gated_turn(&mut harness)?;
        queue(&mut harness, "hello last")?;
        harness.inject_key(&Key::Ctrl('t'))?;
        harness.wait_for_text("Search  >", SETTLE)?;
        harness.inject_key(&Key::Tab)?;
        harness.inject_key(&Key::Char('n'))?;
        harness.wait_for_text("Folder  >", SETTLE)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("Prompt  >", SETTLE)?;
        harness.type_text("hello new")?;
        harness.wait_for_text("Prompt  > hello new", SETTLE)?;
        // Back to the row, and to the filter.
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text_gone("Prompt  >", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        pick(&mut harness, "elsewhere", /*working*/ false)?;
        harness.wait_for_text(
            "1 queued message and 1 unsent message kept as draft",
            STREAM,
        )?;
        release_fixture(&mut harness, RELEASE_REPLY)?;
        let code = harness.quit_with_ctrl_c()?;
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
