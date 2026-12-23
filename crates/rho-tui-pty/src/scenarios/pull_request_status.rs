//! The pull request number on the status line, which the daemon reads
//! through a forge adapter: a script that prints what the scenario put in
//! its files.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{ensure, Context, Result};

use super::{DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner, Step},
    screen::{CellColor, ScreenModel},
    PtyHarness,
};

/// Where the adapter's answers are, beside the workspace.
const FORGE: &str = "forge";

/// Tells rho, without changing anything, that the pull request may have
/// changed: it reads as a `gh pr` command.
const TOUCH: &str = "!!true gh pr";

/// What a terminal that reports its focus sends.
const FOCUS_GAINED: &[u8] = b"\x1b[I";
const FOCUS_LOST: &[u8] = b"\x1b[O";

// Covers: the number comes through `[forges]`; its color follows checks and
// conflicts, and a merged one says so; a new session shows it before its
// first prompt; a branch without one shows the pull request the agent
// links, from the daemon's event, until it gets one of its own. A `gh pr`
// command shows what it changed also while the terminal has no focus.
// Owner: interactive TUI (PTY)
pub(super) const SCENARIO: Scenario = Scenario::new(
    "pull_request_status",
    "Show the branch's or the linked pull request on the status line, as the daemon reads it",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("hello"),
        Step::WaitText {
            text: "fixture response: hello",
            timeout: STREAM,
        },
        Step::Phase("ready_then_conflicting_then_merged"),
        Step::Custom(follow_the_branch),
        Step::Phase("before_the_first_prompt"),
        Step::SubmitText("/new"),
        Step::Custom(|harness| {
            harness.wait_for_screen("the number in a new session", STREAM, |screen| {
                !screen.contains_text("fixture response: hello")
                    && number_after(screen, "(fix)").is_some()
            })
        }),
        Step::Phase("linked"),
        Step::SubmitText("!!git switch -qc other"),
        Step::Custom(|harness| {
            harness.wait_for_screen("no number on the new branch", STREAM, |screen| {
                screen.contains_text("(other)") && number_after(screen, "(other)").is_none()
            })
        }),
        Step::SubmitText(
            // rho declares the link tool to codemode only.
            r#"fixture tools call [{"tool":"codemode","arguments":{"script":"result = call_tool('link_pull_request', {'pull_request': 'https://git.example.com/team/parcel/pulls/15'})"}}]"#,
        ),
        Step::Custom(|harness| {
            harness.wait_for_screen("the linked pull request", STREAM, |screen| {
                number_after(screen, "(other)").is_some_and(|(text, _)| text == "#15")
            })
        }),
        Step::Phase("the_branch_gets_its_own"),
        Step::Custom(open_one_for_the_branch),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup);

pub(super) const AT_LAUNCH: Scenario = Scenario::new(
    "pull_request_at_launch",
    "Show a ready pull request as ready after launch, with no key and no focus event",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

// Covers: in a terminal that never reports its focus, as tmux by default, a
// ready pull request has the ready color after launch, before any input,
// also when the daemon last read it before it was ready.
// Owner: interactive TUI (PTY)
pub(super) fn run_at_launch(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    setup(&home)?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE);
    let spawn = || -> Result<PtyHarness> {
        let mut harness = PtyHarness::spawn_named(&plan, AT_LAUNCH.id)?;
        harness.enable_timing(runner.record_timing);
        if let Some(root) = &runner.artifact_root {
            harness.set_artifact_writer(ArtifactWriter::new(root));
        }
        Ok(harness)
    };
    let mut harness = spawn()?;
    let result = (|| -> Result<()> {
        // A saved session, and the color of one whose checks still run.
        harness.set_phase("save_a_session");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("hello")?;
        harness.wait_for_text("fixture response: hello", STREAM)?;
        harness.wait_for_screen("the branch's number", STREAM, |screen| {
            number_after(screen, "(fix)").is_some()
        })?;
        let undecided = number_after(harness.screen(), "(fix)");
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the first launch exited with code {code}");

        write_pull_request(&home.path().join(FORGE), "open", "passing", "clean")?;
        harness = spawn()?;
        harness.set_phase("launch_without_input");
        harness.wait_for_screen("the ready color", STARTUP, |screen| {
            let shown = number_after(screen, "(fix)");
            shown.is_some() && shown != undecided
        })?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the second launch exited with code {code}");
        Ok(())
    })();

    if result.is_err() && harness.is_running() {
        let _ = harness.kill();
    }
    Ok(ScenarioOutcome {
        id: AT_LAUNCH.id.into(),
        passed: result.is_ok(),
        message: result
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default(),
        timing: harness.timing().clone(),
        artifact_dir: runner.artifact_root.clone(),
    })
}

fn follow_the_branch(harness: &mut PtyHarness) -> Result<()> {
    let forge = forge_of(harness)?;

    // Its checks run, so nothing is decided.
    harness.wait_for_screen("the branch's number", STREAM, |screen| {
        number_after(screen, "(fix)").is_some_and(|(text, _)| text == "#12")
    })?;
    let mut seen: Vec<_> = number_after(harness.screen(), "(fix)")
        .into_iter()
        .collect();
    // Each state shows in a color of its own.
    for mergeable in ["clean", "conflicting"] {
        write_pull_request(&forge, "open", "passing", mergeable)?;
        harness.submit_text(TOUCH)?;
        harness.wait_for_screen(&format!("a color for {mergeable}"), STREAM, |screen| {
            number_after(screen, "(fix)").is_some_and(|shown| !seen.contains(&shown))
        })?;
        seen.extend(number_after(harness.screen(), "(fix)"));
    }

    harness.inject_bytes(FOCUS_LOST)?;
    write_pull_request(&forge, "merged", "passing", "undetermined")?;
    harness.submit_text(TOUCH)?;
    harness.wait_for_text("#12 merged", STREAM)?;
    harness.inject_bytes(FOCUS_GAINED)
}

/// A pull request opened for the branch takes the linked one's place at once.
fn open_one_for_the_branch(harness: &mut PtyHarness) -> Result<()> {
    let forge = forge_of(harness)?;
    std::fs::write(
        forge.join("20.json"),
        pull_request(20, "open", "pending", "clean"),
    )?;
    harness.submit_text(TOUCH)?;
    harness.wait_for_screen("the branch's own pull request", STREAM, |screen| {
        number_after(screen, "(other)").is_some_and(|(text, _)| text == "#20")
    })
}

/// The adapter's folder, beside the workspace.
fn forge_of(harness: &PtyHarness) -> Result<PathBuf> {
    let home = harness
        .working_directory()
        .and_then(Path::parent)
        .context("the workspace has a parent")?;
    Ok(home.join(FORGE))
}

/// The pull request number painted after `branch` on the status line, and
/// its color.
fn number_after(screen: &ScreenModel, branch: &str) -> Option<(String, CellColor)> {
    let rows = screen.rows_text();
    let row = rows.len().checked_sub(2)?;
    let (before, after) = rows[row].split_once(&format!("{branch} #"))?;
    let digits = after
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>();
    // The workspace's path and branch are ASCII, one column each.
    let column = before.len() + branch.len() + 1;
    let cell = screen.cell(u16::try_from(row).ok()?, u16::try_from(column).ok()?)?;
    Some((format!("#{digits}"), cell.fg))
}

fn setup(home: &IsolatedHome) -> Result<()> {
    let forge = home.path().join(FORGE);
    std::fs::create_dir(&forge)?;
    write_pull_request(&forge, "open", "pending", "clean")?;
    std::fs::write(
        forge.join("15.json"),
        pull_request(15, "open", "pending", "clean"),
    )?;
    let script = forge.join("adapter.sh");
    let dir = forge.display();
    std::fs::write(
        &script,
        format!(
            r#"request=$(cat)
case "$1 $request" in
describe*) echo '{{"protocol":1,"name":"Fixture","verbs":["detail"]}}' ;;
branch*'"fix"'*) cat '{dir}/12.json' ;;
branch*) cat '{dir}/20.json' 2>/dev/null || echo null ;;
*'"number":15'*) cat '{dir}/15.json' ;;
*'"number":20'*) cat '{dir}/20.json' ;;
*) cat '{dir}/12.json' ;;
esac
"#
        ),
    )?;
    let command = serde_json::to_string(&["/bin/sh", &script.display().to_string()])?;
    let mut config = std::fs::read_to_string(&home.config_path)?;
    config.push_str(&format!(
        "\n[forges.\"git.example.com\"]\ncommand = {command}\n"
    ));
    std::fs::write(&home.config_path, config)?;
    for args in [
        &["init", "--quiet", "--initial-branch=fix"][..],
        &[
            "remote",
            "add",
            "origin",
            "https://git.example.com/team/parcel.git",
        ],
    ] {
        let git = Command::new("git")
            .args(args)
            .current_dir(&home.workspace)
            .status()
            .context("run git")?;
        ensure!(git.success(), "git {args:?} failed");
    }
    Ok(())
}

/// Has the adapter answer that the branch's pull request is so.
fn write_pull_request(forge: &Path, state: &str, rollup: &str, mergeable: &str) -> Result<()> {
    // Whole at once: the daemon may read it at any time.
    let new = forge.join("12.json.new");
    std::fs::write(&new, pull_request(12, state, rollup, mergeable))?;
    std::fs::rename(new, forge.join("12.json"))?;
    Ok(())
}

fn pull_request(number: u32, state: &str, rollup: &str, mergeable: &str) -> String {
    serde_json::json!({
        "repo": { "owner": "team", "name": "parcel" },
        "number": number,
        "title": "Add the express lane",
        "url": format!("https://git.example.com/team/parcel/pulls/{number}"),
        "state": state,
        "rollup": rollup,
        "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c",
        "review": "approved",
        "mergeable": mergeable,
    })
    .to_string()
}
