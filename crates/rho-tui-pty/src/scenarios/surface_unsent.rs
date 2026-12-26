//! What the user entered on a surface and has not sent is there again
//! wherever the surface is built anew, and gone once it was sent.

use anyhow::{ensure, Result};

use super::{
    config, daemon_resume::write_daemon_config, fixture_release::release_fixture, SETTLE, STARTUP,
    STREAM,
};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
    PtySize,
};

const SIZE: PtySize = PtySize {
    rows: 40,
    cols: 100,
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "surface_unsent",
    "Unsent choices on a surface outlast another session, a restart and a quit",
    SIZE,
    &[],
    /*smoke*/ false,
);

/// Keyboard stops: File, Keyring, Done, Reason, Token, Send.
const SHOW: &str = concat!(
    r#"fixture tools call [{"tool":"ui","arguments":{"surface":"board","express":""#,
    r#"root = Column([store, done, reason, token, send])\n"#,
    r#"store = ChoicePicker(variant=\"mutuallyExclusive\", options=[{label: \"File\", value: \"file\"}, {label: \"Keyring\", value: \"keyring\"}], value=$/a/store, displayStyle=\"chips\")\n"#,
    r#"done = CheckBox(\"Certificate renewed\", $/a/cert)\n"#,
    r#"reason = TextField(\"Reason\", $/a/reason)\n"#,
    r#"token = TextField(\"Token\", $/token, variant=\"shortText\")\n"#,
    r#"send = Button(Text(\"Send answers\"), \"primary\", Event(\"answers\", {a: $/a}))"}}]"#,
);

/// A later turn that puts one more stop after Send, and runs until released.
const ADD_WHILE_RUNNING: &str = concat!(
    r#"fixture tools call [{"tool":"ui","arguments":{"surface":"board","express":""#,
    r#"surface(\"board\", update=true)\n"#,
    r#"root = Column([store, done, reason, token, send, later])\n"#,
    r#"later = CheckBox(\"Notes read\", $/a/later)"}},"#,
    r#"{"tool":"bash","arguments":{"command":"until [ -e .rho-fixture-release-board ]; do sleep 0.05; done"}}]"#,
);

const REASON: &str = "because it works";
const PASSWORD: &str = "hunter2-hunter2";

fn focus_board(harness: &mut PtyHarness) -> Result<()> {
    harness.inject_key(&Key::Alt('u'))?;
    harness.wait_for_text("Tab move", SETTLE)
}

fn leave_board(harness: &mut PtyHarness) -> Result<()> {
    harness.inject_key(&Key::Esc)?;
    harness.wait_for_text("Alt+U interact", SETTLE)
}

fn wait_for_answers(harness: &mut PtyHarness) -> Result<()> {
    for shown in ["● File", "○ Keyring", "■ Certificate renewed", REASON] {
        harness.wait_for_text(shown, STREAM)?;
    }
    harness.wait_for_text("Alt+U interact", SETTLE)
}

/// The drafts database as it lies on disk, its log included.
fn saved_bytes(home: &IsolatedHome) -> Vec<u8> {
    ["tui-drafts.sqlite3", "tui-drafts.sqlite3-wal"]
        .iter()
        .flat_map(|file| std::fs::read(home.rho_home().join(file)).unwrap_or_default())
        .collect()
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|window| window == text.as_bytes())
}

// Covers: a choice, a check and a text entered on a surface come back after
// another session, also while the turn that changed the surface still runs,
// a daemon restart and a quit, a password never reaches the
// disk, Enter takes a choice back, and what was sent does not come back.
// Owner: interactive TUI as a daemon client
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, SIZE)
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
        harness.set_phase("enter_answers");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text(SHOW)?;
        harness.wait_for_text("Alt+U interact", STREAM)?;
        harness.wait_for_text("Type a message", STREAM)?;
        let (session, path) = config::find_latest_session(&home)?;
        // Reopen a board saved before ui stopped accepting obscured fields.
        ensure!(harness.quit_with_exit_command()? == 0, "seed run failed");
        home.stop_daemon();
        let saved = std::fs::read_to_string(&path)?;
        std::fs::write(path, saved.replace("shortText", "obscured"))?;
        let resumed = plan.clone().with_arg("--resume").with_arg(&session);
        harness = spawn(&resumed)?;
        harness.wait_for_text("Alt+U interact", STREAM)?;
        focus_board(&mut harness)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("● File", SETTLE)?;
        for _ in 0..2 {
            harness.inject_key(&Key::Tab)?;
        }
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("■ Certificate renewed", SETTLE)?;
        harness.inject_key(&Key::Tab)?;
        harness.type_text(REASON)?;
        harness.wait_for_text(REASON, SETTLE)?;
        harness.inject_key(&Key::Tab)?;
        harness.type_text(PASSWORD)?;
        harness.wait_for_text(&"•".repeat(PASSWORD.len()), SETTLE)?;
        harness.inject_key(&Key::Enter)?;
        leave_board(&mut harness)?;

        harness.set_phase("another_session_and_back");
        harness.submit_text("/new")?;
        harness.wait_for_text_gone("Certificate renewed", SETTLE)?;
        harness.submit_text(&format!("/resume {session}"))?;
        wait_for_answers(&mut harness)?;
        ensure!(
            !harness.screen().contents().contains('•'),
            "the password field was filled again"
        );

        harness.set_phase("away_while_the_turn_that_changed_the_board_runs");
        harness.submit_text(ADD_WHILE_RUNNING)?;
        harness.wait_for_text("□ Notes read", STREAM)?;
        focus_board(&mut harness)?;
        harness.inject_key(&Key::Up)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("■ Notes read", SETTLE)?;
        leave_board(&mut harness)?;
        harness.submit_text("/new")?;
        harness.wait_for_text_gone("Certificate renewed", SETTLE)?;
        harness.submit_text(&format!("/resume {session}"))?;
        harness.wait_for_text("■ Notes read", STREAM)?;
        wait_for_answers(&mut harness)?;
        release_fixture(&mut harness, ".rho-fixture-release-board")?;
        harness.wait_for_text("Type a message", STREAM)?;

        harness.set_phase("daemon_restart");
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
        wait_for_answers(&mut harness)?;

        harness.set_phase("quit_and_resume");
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the first run exited with code {code}");
        let saved = saved_bytes(&home);
        ensure!(holds(&saved, REASON), "the entered text is not on disk");
        ensure!(!holds(&saved, PASSWORD), "the password is on disk");
        harness = spawn(&resumed)?;
        wait_for_answers(&mut harness)?;

        harness.set_phase("take_a_choice_back_and_send");
        focus_board(&mut harness)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("○ File", SETTLE)?;
        harness.inject_key(&Key::Tab)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("● Keyring", SETTLE)?;
        for _ in 0..3 {
            harness.inject_key(&Key::Up)?;
        }
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text(r#""store":["keyring"]"#, STREAM)?;
        harness.wait_for_text("Type a message", STREAM)?;

        harness.set_phase("sent_answers_stay_gone");
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the resumed run exited with code {code}");
        harness = spawn(&resumed)?;
        harness.wait_for_text("Alt+U interact", STREAM)?;
        for empty in [
            "○ File",
            "○ Keyring",
            "□ Certificate renewed",
            "□ Notes read",
        ] {
            harness.wait_for_text(empty, SETTLE)?;
        }
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the last run exited with code {code}");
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
