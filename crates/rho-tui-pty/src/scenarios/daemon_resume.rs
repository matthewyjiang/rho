//! `rho --resume <id>` follows the saved session in the daemon and shows its
//! conversation as the session's first run drew it (#1667).

use anyhow::{Context, Result};

use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    pty::PtySize,
    scenario::{ScenarioOutcome, ScenarioRunner},
};

use super::{config, STARTUP, STREAM};

pub(super) const DAEMON_RESUME_ID: &str = "daemon_resume";
pub(super) const SCENARIO: crate::scenario::Scenario = crate::scenario::Scenario::new(
    DAEMON_RESUME_ID,
    "Resume a saved session in the daemon and show its conversation",
    super::DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

const SIZE: PtySize = PtySize {
    rows: 28,
    cols: 100,
};
/// Writes a file, then runs a script that calls one tool.
const SEED_PROMPT: &str = r#"fixture tools call [{"tool":"write","arguments":{"path":"resumed.txt","content":"first\nsecond\n"}},{"tool":"codemode","arguments":{"script":"call_tool('read_file', {'path': 'resumed.txt'})"}}]"#;
/// How the prompt starts, before its row wraps.
const PROMPT_START: &str = "fixture tools call";
/// The fixture's answer once its calls return.
const ANSWER: &str = "tools calls complete: 2";
/// How the first call's card starts.
const FIRST_CARD: &str = "write(resumed.txt)";
/// What the script's card shows once it ended.
const SCRIPT_CARD: &str = "codemode(1 call)";

pub(super) fn is_daemon_resume_scenario(name: &str) -> bool {
    name == DAEMON_RESUME_ID
}

// Covers: the TUI resuming a saved session shows its prompt, the tool cards
// as the session's first run drew them, with a write's diff and a script's
// call count, and the answer;
// `--agent` may name the agent the session was saved as, and any other is
// refused before the TUI opens.
// Owner: interactive TUI as a daemon client
pub(super) fn run_daemon_resume(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    // Dropped after the harnesses, so the daemon the resume started stops
    // once nothing is attached to it.
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let spawn = |plan: &RhoLaunchPlan| -> Result<PtyHarness> {
        let mut harness = PtyHarness::spawn_named(plan, DAEMON_RESUME_ID)?;
        harness.enable_timing(runner.record_timing);
        if let Some(root) = &runner.artifact_root {
            harness.set_artifact_writer(ArtifactWriter::new(root));
        }
        Ok(harness)
    };

    // The seed run draws the cards the resume's replay must match.
    let mut harness = spawn(&plan)?;
    let seeded = (|| -> Result<Vec<String>> {
        harness.set_phase("seed");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text(SEED_PROMPT)?;
        harness.wait_for_text(ANSWER, STREAM)?;
        harness.wait_for_text(SCRIPT_CARD, STREAM)?;
        let cards = card_rows(&harness.screen().contents())
            .context("the seed transcript shows no write card")?;
        let code = harness.quit_with_exit_command()?;
        anyhow::ensure!(code == 0, "seed session exited with code {code}");
        Ok(cards)
    })();

    let result = seeded.and_then(|cards| {
        let (session_id, _) = config::find_latest_session(&home)?;
        harness = spawn(
            &plan
                .clone()
                .with_arg("--agent")
                .with_arg("default")
                .with_arg("--resume")
                .with_arg(&session_id),
        )?;
        harness.set_phase("resume_in_daemon");
        harness.wait_for_text(ANSWER, STARTUP)?;
        // The replay arrives in one batch, so the answer's frame holds the
        // rows before it too.
        for row in &cards {
            harness.wait_for_text(row, STREAM)?;
        }
        harness.wait_for_text(PROMPT_START, STREAM)?;
        let code = harness.quit_with_exit_command()?;
        anyhow::ensure!(code == 0, "daemon session exited with code {code}");

        super::pickers::setup_edit_user_agent(&home)?;
        harness = spawn(
            &plan
                .clone()
                .with_arg("--agent")
                .with_arg("editable-fixture")
                .with_arg("--resume")
                .with_arg(&session_id),
        )?;
        harness.set_phase("resume_as_another_agent");
        harness.wait_for_text("as selected agent 'editable-fixture'", STARTUP)?;
        let code = harness.wait_for_exit(STARTUP)?;
        anyhow::ensure!(code != 0, "a resume as another agent exited cleanly");
        Ok(())
    });

    if result.is_err() && harness.is_running() {
        let _ = harness.kill();
    }
    Ok(ScenarioOutcome {
        id: DAEMON_RESUME_ID.into(),
        passed: result.is_ok(),
        message: result
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default(),
        timing: harness.timing().clone(),
        artifact_dir: runner.artifact_root.clone(),
    })
}

/// Config for a daemon-hosted fixture session whose tools run without
/// asking.
pub(super) fn write_daemon_config(home: &IsolatedHome) -> Result<()> {
    write_daemon_config_in_mode(home, "bypass")
}

/// Config for a daemon-hosted fixture session in `permission_mode`.
pub(super) fn write_daemon_config_in_mode(
    home: &IsolatedHome,
    permission_mode: &str,
) -> Result<()> {
    std::fs::write(
        &home.config_path,
        format!(
            r#"web_search.mode = "off"

[model]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"

[behavior]
permission_mode = "{permission_mode}"
credential_store = "file"
"#
        ),
    )?;
    Ok(())
}

/// The rows of the calls' cards, from the first card to the answer.
fn card_rows(screen: &str) -> Option<Vec<String>> {
    let cards = &screen[screen.find(FIRST_CARD)?..screen.find(ANSWER)?];
    Some(
        cards
            .lines()
            .map(str::trim)
            .filter(|row| !row.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}
