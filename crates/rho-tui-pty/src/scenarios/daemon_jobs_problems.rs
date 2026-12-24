//! `/jobs` when something went wrong: a turn that failed, a start the daemon
//! refused, a terminal too narrow for its hints, and a daemon that stopped
//! (#2710).

use anyhow::{ensure, Result};

use super::{daemon_resume::write_daemon_config, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner, Step},
};

const ENV: &[(&str, &str)] = &[("OPENAI_API_KEY", "sk-test-matrix")];

// Covers: in `/jobs` a session whose turn failed reads `failed` with why,
// and the filter finds it by that word; a start the daemon refuses keeps the
// folder, too long for its field, the worktree choice and the prompt for the
// next `n`, or the prompt alone for `m` once the session opened; and a narrow
// terminal drops whole key hints and keeps the most useful.
// Owner: interactive TUI as a daemon client
pub(super) const REFUSED_SCENARIO: Scenario = Scenario::new(
    "daemon_jobs_view_failures",
    "Show a failed session, a refused start and whole key hints in /jobs",
    DEFAULT_SIZE,
    REFUSED_STEPS,
    /*smoke*/ false,
)
.with_setup(write_daemon_config)
.with_env(ENV);

const REFUSED_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("/jobs"),
    Step::WaitText {
        text: "No jobs are running",
        timeout: SETTLE,
    },
    // The session opens, and only its prompt is refused: `m` on it has the
    // prompt, since `n` would open another.
    Step::Phase("refused_prompt"),
    Step::Key(Key::Char('n')),
    Step::WaitText {
        text: "Workspace:",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Prompt:",
        timeout: SETTLE,
    },
    Step::TypeText("/agent:planner"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "could not send the prompt",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "▸ failed",
        timeout: STREAM,
    },
    Step::Key(Key::Char('m')),
    Step::WaitText {
        text: "Message: /agent:planner█",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Message:",
        timeout: SETTLE,
    },
    Step::Phase("failed_turn"),
    Step::Key(Key::Char('n')),
    Step::WaitText {
        text: "Workspace:",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Prompt:",
        timeout: SETTLE,
    },
    Step::TypeText("fixture provider diagnostic"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "deterministic provider failure",
        timeout: STREAM,
    },
    Step::Key(Key::Char('/')),
    Step::TypeText("failed"),
    Step::WaitText {
        text: "Filter: failed",
        timeout: SETTLE,
    },
    Step::AssertText("▸ failed"),
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Filter:",
        timeout: SETTLE,
    },
    Step::Phase("refused_start"),
    Step::Key(Key::Char('n')),
    Step::WaitText {
        text: "Worktree: off",
        timeout: SETTLE,
    },
    // Longer than the field, which keeps the end and the cursor in view.
    Step::TypeText(
        "/a-long-folder-name/another-long-folder-name/one-more-long-folder-name/missing",
    ),
    Step::WaitText {
        text: "/missing█",
        timeout: SETTLE,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Prompt:",
        timeout: SETTLE,
    },
    Step::TypeText("keep this prompt"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "could not start session",
        timeout: STREAM,
    },
    Step::Key(Key::Char('n')),
    Step::WaitText {
        text: "/missing█",
        timeout: SETTLE,
    },
    Step::AssertText("Worktree: new git worktree and branch"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Prompt: keep this prompt█",
        timeout: SETTLE,
    },
    Step::AssertText("Worktree: new git worktree and branch"),
    Step::Key(Key::Esc),
    Step::Phase("narrow"),
    Step::Resize { rows: 24, cols: 80 },
    Step::WaitText {
        text: "│ Enter attach · m message · c cancel · Tab next ask · Esc close ",
        timeout: SETTLE,
    },
    Step::Resize { rows: 24, cols: 60 },
    Step::WaitText {
        text: "│ Enter attach · m message · Tab next ask · Esc close│",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

pub(super) const STOPPED_SCENARIO: Scenario = Scenario::new(
    "daemon_jobs_view_stopped",
    "Say in /jobs that the daemon stopped, and list its jobs once one runs again",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

// Covers: once the daemon this TUI's session ran in stops, an open `/jobs`
// says so in place of the jobs it listed, as one opened after does, without
// starting a daemon; once one runs again, it lists that one's jobs.
// Owner: interactive TUI as a daemon client
pub(super) fn run_stopped(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    const STOPPED: &str = "could not list jobs: rho daemon is not running";

    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let rho = |args: &[&str]| -> Result<()> {
        let ran = home
            .command(&runner.binary)
            .current_dir(&home.workspace)
            .args(args)
            .env("RHO_TUI_TEST_MODE", "matrix")
            // The daemon this starts reads its fixtures' release markers
            // here.
            .env("RHO_TUI_FIXTURE_WORKSPACE", &home.workspace)
            .env("OPENAI_API_KEY", "sk-test-matrix")
            .output()?;
        ensure!(
            ran.status.success(),
            "rho {args:?} failed: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        Ok(())
    };
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let mut harness = PtyHarness::spawn_named(&plan, STOPPED_SCENARIO.id)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = (|| -> Result<()> {
        harness.set_phase("launch");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("hello")?;
        harness.wait_for_text("fixture response", STREAM)?;
        harness.submit_text("/jobs")?;
        harness.wait_for_text("▸ completed", STREAM)?;

        harness.set_phase("stop_while_open");
        rho(&["daemon", "stop"])?;
        harness.wait_for_text(STOPPED, STREAM)?;
        ensure!(
            !harness.screen().contents().contains("▸ completed"),
            "/jobs still lists a job of the stopped daemon"
        );

        harness.set_phase("open_while_stopped");
        // Nothing is listed to attach to, so Enter only closes the view.
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text_gone(STOPPED, SETTLE)?;
        harness.submit_text("/jobs")?;
        harness.wait_for_text(STOPPED, STREAM)?;

        harness.set_phase("start_again");
        rho(&["run", "--detach", "fixture gated reply"])?;
        harness.wait_for_text("▸ running", STREAM)?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the TUI exited with code {code}");
        Ok(())
    })();

    if result.is_err() && harness.is_running() {
        let _ = harness.kill();
    }
    Ok(ScenarioOutcome {
        id: STOPPED_SCENARIO.id.into(),
        passed: result.is_ok(),
        message: result
            .err()
            .map(|error| format!("{error:#}\ndaemon log:\n{}", home.daemon_log()))
            .unwrap_or_default(),
        timing: harness.timing().clone(),
        artifact_dir: runner.artifact_root.clone(),
    })
}
