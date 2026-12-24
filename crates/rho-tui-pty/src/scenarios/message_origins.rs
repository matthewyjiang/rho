//! The TUI shows who wrote a user message the person did not: another
//! session's prompt as a one-line card that expands to the whole message,
//! and rho's restart turn as the notice it shows live, on replay too.

use anyhow::{ensure, Context, Result};
use serde_json::json;

use super::{config, daemon_resume::write_daemon_config, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::MouseButton,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
    screen::ScreenModel,
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "message_origins",
    "Show another session's prompt as its card and rho's restart turn as a notice, live and replayed",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

/// The message the started session steers back, two lines long.
const SENT: &str = "PR 1 is ready for review\nCI is green.";
/// The collapsed card's title ends with the message's first line.
const CARD_TAIL: &str = "· PR 1 is ready for review";
/// What only the expanded card shows: the line that names the sender.
const FROM: &str = "from session ";
/// What clients see for rho's restart turn (`app::RESUME_NOTICE`).
const RESUME_NOTICE: &str = "rho daemon restarted mid-turn; continuing the interrupted turn";
/// The idle composer's placeholder; a running turn shows `esc abort`.
const IDLE_COMPOSER: &str = "Type a message";

/// The row of the sent message's card, which only a card draws: `↳ ` and
/// the sender before the message's first line.
fn card_row(screen: &ScreenModel) -> Option<usize> {
    screen.rows_text().iter().position(|line| is_card(line))
}

fn is_card(line: &str) -> bool {
    line.trim_start().starts_with("↳ ") && line.contains(CARD_TAIL)
}

/// Fails unless the screen shows exactly one row that `shows`.
fn ensure_once(harness: &PtyHarness, what: &str, shows: impl Fn(&str) -> bool) -> Result<()> {
    let count = harness
        .screen()
        .rows_text()
        .iter()
        .filter(|line| shows(line))
        .count();
    ensure!(
        count == 1,
        "expected one {what}, found {count}:\n{}",
        harness.screen().contents()
    );
    Ok(())
}

/// The prompt that starts a session which steers [`SENT`] into `session`,
/// this one, whose turn waits for it meanwhile, so the steer always finds
/// it running.
fn send_back(session: &str) -> String {
    let back = json!({"action": "steer", "session": session, "prompt": SENT});
    let calls = json!([
        {
            "action": "new",
            "workspace": "$WORKSPACE",
            "prompt": format!("fixture sessions call {back}"),
        },
        {"action": "wait", "session": "$NEW", "timeout_secs": 30},
    ]);
    format!("fixture sessions call {calls}")
}

// Covers: a steer another session sends shows, live and on replay, as a
// one-line card naming its sender, which a click expands to the line naming
// the sending session; rho's restart turn shows as the notice live clients
// see, also once the session is resumed, rather than as the person's
// message. Without origins both read as the person's own message.
// Owner: interactive TUI as a daemon client (`tui::sent_message`).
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
        harness.set_phase("open");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("hello")?;
        harness.wait_for_text("fixture response: hello", STREAM)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        let (session, _) = config::find_latest_session(&home)?;

        harness.set_phase("sent_live");
        harness.submit_text(&send_back(&session))?;
        // The batch's turn ends below the card, with its `Worked for` line,
        // and the rail shows the started session finished: then nothing
        // moves the card's row.
        harness.wait_for_screen("the sent message's card, settled", STREAM, |screen| {
            let rows = screen.rows_text();
            let ended = rows.iter().rposition(|line| line.contains("Worked for"));
            let complete = rows
                .iter()
                .rposition(|line| line.contains("sessions calls complete: 2"));
            card_row(screen).is_some()
                && complete
                    .zip(ended)
                    .is_some_and(|(complete, ended)| ended > complete)
                && rows.iter().any(|line| line.contains("1 finished"))
        })?;
        ensure_once(&harness, "sent message card", is_card)?;
        let screen = harness.screen().contents();
        ensure!(
            !screen.contains(FROM),
            "the sent message's card is not collapsed:\n{screen}"
        );

        harness.set_phase("sent_expanded");
        let row = card_row(harness.screen()).context("the card left the screen")? as u16 + 1;
        harness.mouse(MouseButton::Left, 3, row, true)?;
        harness.mouse(MouseButton::Left, 3, row, false)?;
        harness.wait_for_text(FROM, SETTLE)?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the TUI exited with code {code}");

        harness.set_phase("sent_replayed");
        let resume = plan.clone().with_arg("--resume").with_arg(&session);
        harness = spawn(&resume)?;
        harness.wait_for_screen("the replayed card", STARTUP, |screen| {
            card_row(screen).is_some()
        })?;
        ensure_once(&harness, "replayed card", is_card)?;
        let screen = harness.screen().contents();
        ensure!(
            !screen.contains(FROM),
            "the replayed card is not collapsed:\n{screen}"
        );

        harness.set_phase("restart_live");
        harness.submit_text("fixture delay")?;
        harness.wait_for_text("partial assistant before cancellation", STREAM)?;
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
        harness.wait_for_text(RESUME_NOTICE, STREAM)?;
        harness.wait_for_text("fixture response: The rho daemon restarted", STREAM)?;
        harness.wait_for_text(IDLE_COMPOSER, SETTLE)?;
        ensure_once(&harness, "restart notice", |line| {
            line.contains(RESUME_NOTICE)
        })?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the TUI exited with code {code}");

        harness.set_phase("restart_replayed");
        harness = spawn(&resume)?;
        harness.wait_for_text("fixture response: The rho daemon restarted", STARTUP)?;
        harness.wait_for_text(RESUME_NOTICE, SETTLE)?;
        ensure_once(&harness, "replayed restart notice", |line| {
            line.contains(RESUME_NOTICE)
        })?;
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
