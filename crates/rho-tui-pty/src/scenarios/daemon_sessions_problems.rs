//! The list of sessions when something went wrong: a turn that failed, a
//! start the daemon refused, and a daemon that stopped (#2710).

use anyhow::{ensure, Result};

use super::{
    daemon_resume::{write_daemon_config, write_daemon_config_in_mode},
    DEFAULT_SIZE, SETTLE, STARTUP, STREAM,
};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner, Step},
};

const ENV: &[(&str, &str)] = &[("OPENAI_API_KEY", "sk-test-matrix")];

// Covers: the filter finds a failed turn by state. The list shows why it
// failed, with PgDn in a small window. A refused start keeps the folder, the worktree
// choice and the prompt for the next `n`, or the prompt alone for `m` once
// the session opened; text the list still holds as it closes is in the
// message box of the session it was for, and a refused start's, whose folder
// is not there, in the one on screen.
// Owner: interactive TUI as a daemon client
pub(super) const REFUSED_SCENARIO: Scenario = Scenario::new(
    "daemon_sessions_list_failures",
    "Show a failed session and keep what a refused start was given",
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
        text: "no sessions",
        timeout: SETTLE,
    },
    // The session opens, and only its prompt is refused: `m` on it has the
    // prompt, since `n` would open another.
    Step::Phase("refused_prompt"),
    Step::Key(Key::Tab),
    Step::Key(Key::Char('n')),
    Step::WaitText {
        text: "Folder  >",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Prompt  >",
        timeout: SETTLE,
    },
    Step::TypeIntoField("/agent:planner"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "could not send the prompt",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "✗ ",
        timeout: STREAM,
    },
    Step::Key(Key::Char('m')),
    Step::WaitText {
        text: "Message > /agent:planner",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Message >",
        timeout: SETTLE,
    },
    Step::Phase("failed_turn"),
    Step::Key(Key::Char('n')),
    Step::WaitText {
        text: "Folder  >",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Prompt  >",
        timeout: SETTLE,
    },
    Step::SubmitText("fixture provider diagnostic"),
    Step::WaitTextGone {
        text: "Prompt  >",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::TypeIntoField("failed diagnostic"),
    Step::WaitText {
        text: "deterministic provider",
        timeout: STREAM,
    },
    Step::AssertText("✗ "),
    // Too long for a small window, whose last line says so until its end
    // shows.
    Step::Resize { rows: 12, cols: 26 },
    Step::WaitText {
        text: "PgDn for",
        timeout: SETTLE,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::PageDown),
    Step::Key(Key::PageDown),
    Step::Key(Key::PageDown),
    Step::WaitTextGone {
        text: "PgDn for",
        timeout: SETTLE,
    },
    Step::Resize {
        rows: DEFAULT_SIZE.rows,
        cols: DEFAULT_SIZE.cols,
    },
    Step::Key(Key::Esc),
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "failed diagnostic",
        timeout: SETTLE,
    },
    Step::Phase("refused_start"),
    Step::Key(Key::Tab),
    Step::Key(Key::Char('n')),
    Step::WaitText {
        text: "Folder  >",
        timeout: SETTLE,
    },
    Step::TypeIntoField("/missing"),
    Step::Key(Key::Tab),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Prompt  >",
        timeout: SETTLE,
    },
    Step::TypeIntoField("keep this prompt"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "could not start the session",
        timeout: STREAM,
    },
    // The path can wrap in the middle of a folder name.
    Step::Custom(|harness| {
        let list = harness
            .screen()
            .rows_text()
            .iter()
            .filter_map(|row| row.split_once('│').map(|(left, _)| left.trim()))
            .collect::<String>();
        ensure!(
            list.contains("/missing:"),
            "missing folder not named: {list}"
        );
        Ok(())
    }),
    Step::Key(Key::Char('n')),
    // Only the form says this; the refusal on screen names the folder too.
    Step::WaitText {
        text: "Tab no worktree",
        timeout: SETTLE,
    },
    Step::AssertText("/missing"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "keep this prompt",
        timeout: SETTLE,
    },
    Step::AssertText("Tab no worktree"),
    Step::Phase("close_with_unsent_text"),
    // Back to the row, and to the filter.
    Step::Key(Key::Esc),
    Step::Key(Key::Esc),
    Step::TypeIntoField("failed diagnostic"),
    Step::WaitText {
        text: "✗ ",
        timeout: SETTLE,
    },
    Step::Key(Key::Tab),
    Step::Key(Key::Char('m')),
    Step::WaitText {
        text: "Message >",
        timeout: SETTLE,
    },
    Step::TypeIntoField("for the failed one"),
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Message >",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitTextGone {
        text: "Esc",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "for the failed one",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "keep this prompt",
        timeout: SETTLE,
    },
    Step::Key(Key::Ctrl('c')),
    Step::WaitTextGone {
        text: "for the failed one",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

pub(super) const STOPPED_SCENARIO: Scenario = Scenario::new(
    "daemon_sessions_list_stopped",
    "Say in the list that the daemon stopped, and list its sessions once one runs again",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

// Covers: once the daemon stops, an open list says so, as one opened after
// does, without starting a daemon, before this TUI's first prompt opened its
// session and after; once one runs again, it lists that one's sessions, and
// answers what they ask.
// Owner: interactive TUI as a daemon client
pub(super) fn run_stopped(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    const STOPPED: &str = "could not list sessions:";

    let home = IsolatedHome::new()?;
    write_daemon_config_in_mode(&home, "supervised")?;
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
        for (prompted, listed) in [(false, "+ New"), (true, "Recent")] {
            if prompted {
                harness.set_phase("prompt");
                harness.submit_text("hello")?;
                harness.wait_for_text("fixture response", STREAM)?;
            }
            harness.submit_text("/jobs")?;
            harness.wait_for_text(listed, STREAM)?;

            harness.set_phase("stop_while_open");
            rho(&["daemon", "stop"])?;
            harness.wait_for_text(STOPPED, STREAM)?;

            harness.set_phase("open_while_stopped");
            harness.inject_key(&Key::Ctrl('t'))?;
            harness.wait_for_text_gone(STOPPED, SETTLE)?;
            harness.submit_text("/jobs")?;
            harness.wait_for_text(STOPPED, STREAM)?;
            ensure!(
                rho(&["daemon", "status"]).is_err(),
                "the list of sessions started the daemon"
            );
            if !prompted {
                harness.inject_key(&Key::Ctrl('t'))?;
                harness.wait_for_text_gone(STOPPED, SETTLE)?;
            }
        }

        harness.set_phase("start_again");
        rho(&["run", "--detach", "fixture tool"])?;
        harness.wait_for_text("Needs you", STREAM)?;
        // The list may have selected this TUI's session, had it come back
        // before the other opened; one opened now selects the other.
        harness.inject_key(&Key::Ctrl('t'))?;
        harness.wait_for_text_gone("+ New", SETTLE)?;
        harness.submit_text("/jobs")?;
        harness.wait_for_text("Needs you", STREAM)?;
        harness.inject_key(&Key::Tab)?;
        harness.wait_for_text("y allow once", SETTLE)?;
        harness.inject_key(&Key::Char('y'))?;
        harness.wait_for_text_gone("Needs you", STREAM)?;
        harness.inject_key(&Key::Ctrl('t'))?;
        harness.wait_for_text_gone("+ New", SETTLE)?;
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
