//! The list of all sessions (Ctrl+T): it answers another project's ask
//! beside a turn, opens that session, and starts, stops, messages, renames
//! and deletes sessions.

use anyhow::{ensure, Result};

use super::{
    daemon_resume::{write_daemon_config, write_daemon_config_in_mode},
    DEFAULT_SIZE, SETTLE, STARTUP, STREAM,
};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::{Key, MouseButton},
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner, Step},
    screen::ScreenModel,
};

const ENV: &[(&str, &str)] = &[("OPENAI_API_KEY", "sk-test-matrix")];

// Covers: from the list, Tab makes letters act: `n` starts a session in a
// folder with a first prompt, which lists as working, and the field keeps the
// end of a folder longer than it in view, with the cursor; `s` then Enter stops
// its turn; `r` renames it; `m` starts its next turn; Enter opens it, and
// this TUI follows that turn to its end; Del refuses the session that is
// open here, and deletes it after Enter once another is.
// Owner: interactive TUI as a daemon client
pub(super) const ACTIONS_SCENARIO: Scenario = Scenario::new(
    "daemon_sessions_list_actions",
    "Start, stop, rename, message, open and delete a session from the list",
    DEFAULT_SIZE,
    ACTIONS_STEPS,
    /*smoke*/ false,
)
.with_setup(write_daemon_config)
.with_env(ENV);

const ACTIONS_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("open_list"),
    Step::Key(Key::Ctrl('t')),
    // This TUI's own session opens with its first prompt.
    Step::WaitText {
        text: "no sessions",
        timeout: SETTLE,
    },
    Step::Phase("start"),
    Step::Key(Key::Tab),
    Step::WaitText {
        text: "n new session",
        timeout: SETTLE,
    },
    Step::Key(Key::Char('n')),
    Step::WaitText {
        text: "Folder  >",
        timeout: SETTLE,
    },
    Step::Custom(type_a_long_folder),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Prompt  >",
        timeout: SETTLE,
    },
    // Not the next turn's prompt: its reply stays on screen, and the release
    // must wait for the next turn's own.
    Step::TypeText("fixture delay"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "● ",
        timeout: STREAM,
    },
    Step::Phase("stop"),
    Step::Key(Key::Char('s')),
    Step::WaitText {
        text: "Enter stop",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitTextGone {
        text: "● ",
        timeout: STREAM,
    },
    Step::Phase("rename"),
    Step::Key(Key::Char('r')),
    Step::WaitText {
        text: "Title   >",
        timeout: SETTLE,
    },
    Step::Key(Key::Home),
    Step::TypeText("Renamed "),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Renamed",
        timeout: STREAM,
    },
    Step::Phase("message"),
    Step::Key(Key::Char('m')),
    Step::WaitText {
        text: "Message >",
        timeout: SETTLE,
    },
    Step::TypeText("fixture gated reply"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "● ",
        timeout: STREAM,
    },
    Step::Phase("open_session"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "reply waiting for release",
        timeout: STREAM,
    },
    Step::Custom(|harness| {
        super::fixture_release::release_fixture(harness, ".rho-fixture-release-reply")
    }),
    Step::WaitText {
        text: "reply completed after release",
        timeout: STREAM,
    },
    super::TURN_IDLE,
    Step::Phase("delete"),
    Step::Key(Key::Ctrl('t')),
    Step::WaitText {
        text: "Recent",
        timeout: STREAM,
    },
    Step::Key(Key::Delete),
    Step::WaitText {
        text: "this session is open here",
        timeout: SETTLE,
    },
    Step::Key(Key::Ctrl('t')),
    Step::WaitTextGone {
        text: "+ New",
        timeout: SETTLE,
    },
    Step::SubmitText("/new"),
    Step::WaitTextGone {
        text: "reply completed after release",
        timeout: SETTLE,
    },
    Step::Key(Key::Ctrl('t')),
    Step::WaitText {
        text: "Renamed",
        timeout: STREAM,
    },
    Step::Key(Key::Delete),
    Step::WaitText {
        text: "Enter delete",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "no sessions",
        timeout: STREAM,
    },
    Step::Key(Key::Ctrl('t')),
    Step::WaitTextGone {
        text: "no sessions",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

/// Goes on typing from the folder the field names to one below it whose path
/// is longer than the field, also at 60 columns.
fn type_a_long_folder(harness: &mut PtyHarness) -> Result<()> {
    const END: &str = "-the-end";
    let name = format!("{}{END}", "long".repeat(16));
    let cwd = harness
        .working_directory()
        .ok_or_else(|| anyhow::anyhow!("pty harness has no working directory"))?;
    std::fs::create_dir(cwd.join(&name))?;
    harness.type_text(&format!("{}{name}", std::path::MAIN_SEPARATOR))?;
    let end_before_cursor =
        |screen: &ScreenModel| screen.text_before_cursor().trim_end().ends_with(END);
    harness.wait_for_screen("the folder's end", SETTLE, end_before_cursor)?;
    harness.resize_and_wait_repaint(DEFAULT_SIZE.rows, 60)?;
    harness.wait_for_screen("the folder's end at 60 columns", SETTLE, end_before_cursor)?;
    harness.resize_and_wait_repaint(DEFAULT_SIZE.rows, DEFAULT_SIZE.cols)
}

// Covers: a TUI under `--no-save`, whose quit cancels the turn of the session
// it follows, starts a session from the list but does not open it.
// Owner: interactive TUI as a daemon client
pub(super) const NO_SAVE_SCENARIO: Scenario = Scenario::new(
    "daemon_sessions_list_no_save",
    "Refuse to open a saved session from the list under --no-save",
    DEFAULT_SIZE,
    NO_SAVE_STEPS,
    /*smoke*/ false,
)
.with_setup(write_daemon_config)
.with_args(&["--no-save"])
.with_env(ENV);

const NO_SAVE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("start"),
    Step::Key(Key::Ctrl('t')),
    Step::WaitText {
        text: "no sessions",
        timeout: SETTLE,
    },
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
    Step::TypeText("hello"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "✓ ",
        timeout: STREAM,
    },
    Step::Phase("open"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "unavailable with --no-save",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

pub(super) const SCENARIO: Scenario = Scenario::new(
    "daemon_sessions_list",
    "Answer another project's ask from the list beside a turn, then open its session",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

/// The other projects' folder names, which their rows show. A session in
/// each waits on an approval.
const OTHER_PROJECT: &str = "parcel";
const THIRD_PROJECT: &str = "atlas";

// Covers: beside a turn here, `/sessions` lists two sessions of other projects
// that wait on an approval first, and shows the selected one's; a letter
// filters and answers nothing until Tab was pressed, after which `y`, though
// pressed twice, answers the selected one alone, and Tab goes to the other; a
// narrow window shows the ask under its row and keeps the answers and Esc;
// Ctrl+T closes the list; a double click on the row moves this TUI to that
// session and its folder, where `/new` stays, and `/resume <id>` to a third;
// and Ctrl+T over an approval asked here opens the
// list, then gives the keyboard back to it.
// Owner: interactive TUI as a daemon client
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    const ASK: &str = "write wants to write";

    let home = IsolatedHome::new()?;
    write_daemon_config_in_mode(&home, "supervised")?;
    let mut third = String::new();
    for project in [OTHER_PROJECT, THIRD_PROJECT] {
        let folder = home.path().join(project);
        std::fs::create_dir_all(&folder)?;
        // Its `write` call asks for approval, with no client attached.
        let detached = home
            .command(&runner.binary)
            .current_dir(&folder)
            .args(["run", "--detach", "fixture tool"])
            .env("RHO_TUI_TEST_MODE", "matrix")
            // The daemon this starts reads its fixtures' release markers
            // here, for every session it hosts.
            .env("RHO_TUI_FIXTURE_WORKSPACE", &home.workspace)
            .env("OPENAI_API_KEY", "sk-test-matrix")
            .output()?;
        ensure!(
            detached.status.success(),
            "rho run --detach failed: {}\ndaemon log:\n{}",
            String::from_utf8_lossy(&detached.stderr),
            home.daemon_log()
        );
        third = String::from_utf8(detached.stdout)?.trim().to_owned();
    }
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let mut harness = PtyHarness::spawn_named(&plan, SCENARIO.id)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = (|| -> Result<()> {
        harness.set_phase("run_a_turn_here");
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("fixture gated reply")?;
        harness.wait_for_text("Esc twice to stop", STREAM)?;

        harness.set_phase("list_beside_the_turn");
        harness.submit_text("/sessions")?;
        let asking = |text: &str| text.matches("asks").count();
        harness.wait_for_screen("both asks first, and the turn here", STREAM, |screen| {
            let text = screen.contents();
            text.contains("Needs you")
                && text.contains(ASK)
                && text.contains("Working")
                && asking(&text) == 2
        })?;

        harness.set_phase("esc_returns_to_the_running_chat");
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_screen("the turn still running beside the list", SETTLE, |screen| {
            screen.contains_text("+ New")
                && screen.contains_text("Esc twice to stop")
                && !screen.contains_text("Tab answer request")
        })?;
        harness.resize_and_wait_full_repaint(28, 80)?;
        harness.wait_for_text_gone("+ New", SETTLE)?;
        harness.wait_for_text("Esc twice to stop", SETTLE)?;
        harness.resize_and_wait_full_repaint(DEFAULT_SIZE.rows, DEFAULT_SIZE.cols)?;
        harness.wait_for_text("+ New", SETTLE)?;
        harness.inject_key(&Key::Ctrl('t'))?;
        harness.wait_for_text("Tab answer request", SETTLE)?;
        harness.set_phase("letters_filter_until_tab");
        harness.inject_key(&Key::Char('y'))?;
        harness.wait_for_text("/ y", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text("Tab answer request", SETTLE)?;
        ensure!(
            asking(&harness.screen().contents()) == 2,
            "a letter answered an ask before Tab"
        );

        harness.set_phase("answer_one_ask_once");
        harness.inject_key(&Key::Tab)?;
        // The answers show once the ask takes keys.
        let answers = |screen: &ScreenModel| {
            let text = screen.contents();
            ["y allow once", "a allow for session", "d deny"]
                .into_iter()
                .all(|hint| text.contains(hint))
        };
        harness.wait_for_screen("the answers beside the chat", SETTLE, answers)?;
        harness.resize(24, 60)?;
        harness.wait_for_screen("the answers in a narrow footer", SETTLE, |screen| {
            answers(screen)
                // Without room for a pane, the ask is under its row.
                && screen
                    .rows_text()
                    .windows(3)
                    .any(|rows| rows[0].contains("asks") && rows[2].contains(ASK))
        })?;
        harness.resize(DEFAULT_SIZE.rows, DEFAULT_SIZE.cols)?;
        harness.inject_key(&Key::Char('y'))?;
        harness.inject_key(&Key::Char('y'))?;
        harness.wait_for_screen(
            "the selection still on the answered row",
            STREAM,
            |screen| {
                let text = screen.contents();
                asking(&text) == 1 && !text.contains(ASK)
            },
        )?;
        harness.inject_key(&Key::Tab)?;
        harness.wait_for_text(ASK, SETTLE)?;
        harness.wait_for_text("y allow once", SETTLE)?;
        harness.inject_key(&Key::Char('y'))?;
        harness.wait_for_text_gone("Needs you", STREAM)?;

        harness.set_phase("close_and_finish_the_turn");
        harness.inject_key(&Key::Ctrl('t'))?;
        harness.wait_for_text_gone("+ New", SETTLE)?;
        super::fixture_release::release_fixture(&mut harness, ".rho-fixture-release-reply")?;
        harness.wait_for_turn_end("reply completed after release", STREAM)?;

        harness.set_phase("click_opens");
        harness.inject_key(&Key::Ctrl('t'))?;
        harness.wait_for_text("Recent", STREAM)?;
        harness.type_text(OTHER_PROJECT)?;
        harness.wait_for_screen("only the other project's row", STREAM, |screen| {
            let text = screen.contents();
            text.contains("✓ ") && text.contains("/ parcel") && !text.contains(THIRD_PROJECT)
        })?;
        // The mouse counts rows from 1.
        let row = harness
            .screen()
            .rows_text()
            .iter()
            .position(|line| line.contains("✓ "))
            .map_or(0, |row| row as u16 + 1);
        harness.mouse(MouseButton::Left, 20, row, /*press*/ true)?;
        harness.mouse(MouseButton::Left, 20, row, /*press*/ false)?;
        harness.wait_for_screen("the other project's session", STREAM, |screen| {
            let text = screen.contents();
            text.contains("+ New")
                && !text.contains("Tab more actions")
                && text.contains("fixture tool")
                && text.contains(OTHER_PROJECT)
        })?;

        harness.set_phase("list_over_an_open_request");
        harness.submit_text("fixture tool")?;
        // Its hints show once it takes keys.
        harness.wait_for_text("Enter confirm", STREAM)?;
        harness.inject_key(&Key::Ctrl('t'))?;
        harness.wait_for_text("Needs you", STREAM)?;
        harness.inject_key(&Key::Ctrl('t'))?;
        harness.wait_for_text_gone("+ New", SETTLE)?;
        harness.wait_for_text("Enter confirm", SETTLE)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text_gone("Enter confirm", STREAM)?;
        harness.wait_for_text("Type a message", STREAM)?;

        harness.set_phase("another_folders_session_by_its_id");
        harness.submit_text("/new")?;
        harness.wait_for_screen("a new session in the same folder", SETTLE, |screen| {
            let text = screen.contents();
            !text.contains("fixture tool") && text.contains(OTHER_PROJECT)
        })?;
        harness.submit_text(&format!("/resume {third}"))?;
        harness.wait_for_screen("the third project's session", STREAM, |screen| {
            let text = screen.contents();
            text.contains("fixture tool")
                && text.contains(THIRD_PROJECT)
                && !text.contains(OTHER_PROJECT)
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
            .map(|error| format!("{error:#}\ndaemon log:\n{}", home.daemon_log()))
            .unwrap_or_default(),
        timing: harness.timing().clone(),
        artifact_dir: runner.artifact_root.clone(),
    })
}
