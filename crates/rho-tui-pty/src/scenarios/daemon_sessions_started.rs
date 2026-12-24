//! What a session of the list started, and one it starts in a git worktree.

use anyhow::Result;

use super::{daemon_resume::write_daemon_config, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    keys::Key,
    scenario::{Scenario, Step},
};

const ENV: &[(&str, &str)] = &[("OPENAI_API_KEY", "sk-test-matrix")];

// Covers: Right on a session shows the subagent it started under it, by its
// title; Enter on that opens its run read-only in place, as the rail and
// `/attach` do, rather than following the session that started it.
// Owner: interactive TUI as a daemon client
pub(super) const CHILD_SCENARIO: Scenario = Scenario::new(
    "daemon_sessions_list_child",
    "Unfold a session's subagent in the list and open its run",
    DEFAULT_SIZE,
    CHILD_STEPS,
    /*smoke*/ false,
)
.with_setup(write_daemon_config)
.with_env(ENV);

const CHILD_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    // The worker's task, `fixture delay`, runs for 30 seconds; the fixture
    // titles its run.
    Step::Phase("start_subagent"),
    Step::SubmitText("fixture subagent rail"),
    Step::WaitText {
        text: "subagent rail fixture dispatched",
        timeout: STREAM,
    },
    Step::Custom(super::subagent_rail::wait_for_worker_row),
    Step::Phase("open"),
    Step::SubmitText("/jobs"),
    Step::WaitText {
        text: "→ here",
        timeout: STREAM,
    },
    Step::Key(Key::Right),
    Step::WaitText {
        text: "└ Fixture run title",
        timeout: SETTLE,
    },
    Step::Phase("open_run"),
    Step::Key(Key::Down),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "q back",
        timeout: STREAM,
    },
    // The view can open on a run still starting, whose journal records the
    // prompt only once the child's session settles.
    Step::WaitText {
        text: "fixture delay",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

// Covers: Tab while starting a session opts it into a git worktree of its
// own (#1673): the session starts, the list of the repository's folder holds
// it, and the filter finds it by the branch the daemon made for it.
// Owner: interactive TUI as a daemon client
pub(super) const WORKTREE_SCENARIO: Scenario = Scenario::new(
    "daemon_sessions_list_worktree",
    "Start a session in its own git worktree from the list and find it by its branch",
    DEFAULT_SIZE,
    WORKTREE_STEPS,
    /*smoke*/ false,
)
.with_setup(setup_repository)
.with_env(ENV);

/// The daemon config, in a workspace that is a git repository with one
/// commit.
fn setup_repository(home: &IsolatedHome) -> Result<()> {
    write_daemon_config(home)?;
    let repo = &home.workspace;
    std::fs::write(repo.join("notes.md"), "base\n")?;
    super::diff_viewer::git(repo, &["init", "-q", "-b", "main"])?;
    super::diff_viewer::git(repo, &["add", "notes.md"])?;
    super::diff_viewer::git(repo, &["commit", "-q", "-m", "init"])?;
    Ok(())
}

const WORKTREE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("open"),
    Step::SubmitText("/resume"),
    Step::WaitText {
        text: "no sessions",
        timeout: SETTLE,
    },
    Step::Phase("new_session_in_a_worktree"),
    Step::Key(Key::Tab),
    Step::Key(Key::Char('n')),
    Step::WaitText {
        text: "Folder  >",
        timeout: SETTLE,
    },
    Step::Key(Key::Tab),
    Step::WaitText {
        text: "Tab no worktree",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Prompt  >",
        timeout: SETTLE,
    },
    Step::TypeIntoField("hello"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "→ done",
        timeout: STREAM,
    },
    Step::Phase("find_it_by_its_branch"),
    Step::Key(Key::Esc),
    // The branch is named for the repository's directory, `workspace`.
    Step::TypeIntoField("rho/workspace-"),
    Step::WaitText {
        text: "Search  > rho/workspace-",
        timeout: SETTLE,
    },
    Step::AssertText("→ done"),
    Step::Key(Key::Ctrl('t')),
    Step::WaitTextGone {
        text: "Search  >",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];
