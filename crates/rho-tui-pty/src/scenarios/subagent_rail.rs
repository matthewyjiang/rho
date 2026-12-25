//! Subagent activity-rail pointer behavior.

use anyhow::{Context, Result};

use super::{
    assert_helpers::{assert_cancelled_rail_click, mouse_row_text},
    DEFAULT_SIZE, SETTLE, STARTUP, STREAM,
};
use crate::{env::IsolatedHome, screen::ScreenModel};
use crate::{
    harness::WaitTimeout,
    keys::{Key, MouseButton},
    scenario::{Scenario, Step},
    PtyHarness,
};

/// Whether `line` is the rail row of a subagent running as `role`. The
/// agent tool's card names the role too, before the rail lists the run.
fn is_rail_row(line: &str, role: &str) -> bool {
    ["└ ◉ ", "├ ◉ ", "└ ", "├ "]
        .iter()
        .any(|branch| line.contains(&format!("{branch}{role}")))
}

/// Waits until the rail lists a subagent running as `role`. `/attach`
/// offers only runs the rail lists, and a daemon session's rail learns of a
/// run from the daemon's jobs, after the card that started it shows.
fn wait_for_rail_row(harness: &mut PtyHarness, role: &'static str) -> Result<()> {
    harness.wait_for_screen("the subagent's rail row", SETTLE, |screen| {
        screen
            .rows_text()
            .iter()
            .any(|line| is_rail_row(line, role))
    })
}

pub(super) fn wait_for_worker_row(harness: &mut PtyHarness) -> Result<()> {
    wait_for_rail_row(harness, "worker")
}

pub(super) fn wait_for_explorer_row(harness: &mut PtyHarness) -> Result<()> {
    wait_for_rail_row(harness, "explorer")
}

fn active_subagent_row(harness: &mut PtyHarness) -> Result<u16> {
    let row_of = |screen: &ScreenModel| {
        screen
            .rows_text()
            .iter()
            .position(|line| is_rail_row(line, "worker"))
    };
    harness.wait_for_screen("active subagent row", SETTLE, |screen| {
        row_of(screen).is_some()
    })?;
    Ok(row_of(harness.screen()).expect("waited for the row") as u16 + 1)
}

fn assert_subagent_rail_mouse_flow(harness: &mut PtyHarness) -> Result<()> {
    let column = 3;
    let row = active_subagent_row(harness)?;
    harness.mouse_move(column, row)?;
    harness.wait_for_text(
        "attach",
        WaitTimeout::secs(10, "subagent hover action hint"),
    )?;

    // A hovered row ends in `⏎ attach · <elapsed>`, and only a snapshot
    // refresh advances the elapsed seconds; the hover hint must survive it.
    let elapsed = |line: &str| line.rsplit("· ").next().unwrap_or_default().to_owned();
    let hovered = elapsed(&mouse_row_text(harness.screen(), row));
    harness.wait_for_screen(
        "subagent rail snapshot refresh",
        WaitTimeout::secs(10, "subagent elapsed tick"),
        |screen| elapsed(&mouse_row_text(screen, row)) != hovered,
    )?;
    let refreshed = mouse_row_text(harness.screen(), row);
    if !refreshed.contains("attach") {
        anyhow::bail!("hover disappeared after snapshot refresh:\n{refreshed}");
    }

    assert_cancelled_rail_click(harness, column, row, "attach")?;

    let row = active_subagent_row(harness)?;
    harness.mouse(MouseButton::Left, column, row, true)?;
    harness.mouse(MouseButton::Left, column, row, false)?;
    harness.wait_for_text(
        "q back",
        WaitTimeout::secs(10, "subagent click release action"),
    )?;
    Ok(())
}

pub(super) const SUBAGENT_RAIL_MOUSE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("spawn_long_running_subagent"),
    Step::SubmitText("fixture subagent rail"),
    Step::WaitText {
        text: "subagent rail fixture dispatched",
        timeout: STREAM,
    },
    Step::Phase("hover_refresh_drag_and_click"),
    Step::Custom(assert_subagent_rail_mouse_flow),
    Step::ExitCommand,
];

pub(super) const SUBAGENT_RAIL_MOUSE_SCENARIO: Scenario = Scenario::new(
    "subagent_rail_mouse",
    "Keep hover through refreshes and activate rows on a completed click",
    DEFAULT_SIZE,
    SUBAGENT_RAIL_MOUSE_STEPS,
    /*smoke*/ false,
);

fn release_follow_up(harness: &mut PtyHarness) -> Result<()> {
    super::release_fixture(harness, ".rho-fixture-release-follow-up")
}

// Covers: a run followed up after its result was delivered, which runs again
// under the same id as a new daemon job, is back on the rail while the
// follow-up works, and its new result reaches the parent.
// Owner: daemon subagent rail.
const SUBAGENT_FOLLOW_UP_RAIL_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("delegate_then_follow_up"),
    Step::SubmitText("fixture agent follow-up"),
    // The first result was delivered, which took its row off the rail, and
    // the parent followed the run up.
    Step::WaitText {
        text: "follow-up sent",
        timeout: STREAM,
    },
    Step::Phase("follow_up_on_the_rail"),
    Step::Custom(wait_for_worker_row),
    Step::Custom(release_follow_up),
    Step::WaitText {
        text: "follow-up result received",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const SUBAGENT_FOLLOW_UP_RAIL_SCENARIO: Scenario = Scenario::new(
    "subagent_follow_up_rail",
    "Show a followed-up run on the rail again while it works",
    DEFAULT_SIZE,
    SUBAGENT_FOLLOW_UP_RAIL_STEPS,
    /*smoke*/ false,
);

/// What the fixture titles every session it starts.
const STARTED_TITLE: &str = "Fixture session title";

/// A draft the scenario leaves in the composer.
const DRAFT: &str = "half a thought";

/// A choice the form of `fixture questionnaire` offers.
const QUESTION: &str = "A cool primary color";

/// Clicks the rail row of the session the turn started.
fn click_started_session(harness: &mut PtyHarness) -> Result<()> {
    let row = harness
        .screen()
        .rows_text()
        .iter()
        .position(|line| is_rail_row(line, STARTED_TITLE))
        .context("the started session's rail row went away")? as u16
        + 1;
    harness.mouse(MouseButton::Left, 3, row, true)?;
    harness.mouse(MouseButton::Left, 3, row, false)?;
    Ok(())
}

/// Waits until the rail counts the session the turn started among the
/// agents working.
fn wait_for_started_session(harness: &mut PtyHarness) -> Result<()> {
    wait_for_rail_row(harness, STARTED_TITLE)?;
    harness.wait_for_text("1 agent working", SETTLE)
}

// Covers: a session the followed session started with `sessions new` is a
// row of the agent rail, by its title, and counts in the status line's
// agents while its turn works; a click on its row follows that session,
// whose turn this TUI then shows; from there the first row of `/attach` goes
// back to the starter while that turn runs, where the unsent text waits. A click leaves a question
// open too, which asks again on return.
// Owner: daemon agent rail.
const STARTED_SESSION_RAIL_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    // The session it starts runs `fixture delay`, for 30 seconds.
    Step::Phase("start_session"),
    Step::SubmitText(
        r#"fixture sessions call [{"action":"new","workspace":"$WORKSPACE","prompt":"fixture delay"}]"#,
    ),
    Step::WaitText {
        text: "sessions calls complete: 1",
        timeout: STREAM,
    },
    Step::Custom(wait_for_started_session),
    Step::Phase("click_its_row_with_a_draft"),
    Step::TypeText(DRAFT),
    Step::WaitText {
        text: DRAFT,
        timeout: SETTLE,
    },
    Step::Custom(click_started_session),
    Step::WaitText {
        text: "partial assistant before cancellation",
        timeout: STREAM,
    },
    Step::WaitTextGone {
        text: DRAFT,
        timeout: SETTLE,
    },
    // Its turn runs, and goes on without this TUI.
    Step::Phase("back_to_the_starter"),
    Step::SubmitText("/attach"),
    Step::WaitText {
        text: "attaching goes back to it",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "sessions calls complete: 1",
        timeout: STREAM,
    },
    Step::WaitText {
        text: DRAFT,
        timeout: SETTLE,
    },
    Step::Key(Key::Ctrl('c')),
    Step::WaitTextGone {
        text: DRAFT,
        timeout: SETTLE,
    },
    Step::Phase("leave_a_question_open"),
    Step::SubmitText("fixture questionnaire"),
    Step::WaitText {
        text: QUESTION,
        timeout: STREAM,
    },
    Step::Custom(click_started_session),
    Step::WaitText {
        text: "partial assistant before cancellation",
        timeout: STREAM,
    },
    Step::SubmitText("/attach"),
    Step::WaitText {
        text: "attaching goes back to it",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    // It takes keys once it says so.
    Step::WaitText {
        text: "Enter submit",
        timeout: STREAM,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Type a message",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const STARTED_SESSION_RAIL_SCENARIO: Scenario = Scenario::new(
    "started_session_rail",
    "Show a session the session started on the agent rail and follow it from there",
    DEFAULT_SIZE,
    STARTED_SESSION_RAIL_STEPS,
    /*smoke*/ false,
);

// Covers: `/attach` lists a session the followed session started, by its
// title under the agent it runs as, beside the runs; Enter on it follows
// that session, whose turn this TUI then shows, as a click on its rail row
// does.
// Owner: attach picker, as a daemon client.
const ATTACH_STARTED_SESSION_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("start_session"),
    Step::SubmitText(
        r#"fixture sessions call [{"action":"new","workspace":"$WORKSPACE","prompt":"fixture delay"}]"#,
    ),
    Step::WaitText {
        text: "sessions calls complete: 1",
        timeout: STREAM,
    },
    Step::Custom(wait_for_started_session),
    Step::Phase("open_attach_picker"),
    Step::SubmitText("/attach"),
    Step::WaitText {
        text: "attach agent",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "attaching follows it",
        timeout: SETTLE,
    },
    Step::AssertText(STARTED_TITLE),
    Step::Phase("follow_it"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "partial assistant before cancellation",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const ATTACH_STARTED_SESSION_SCENARIO: Scenario = Scenario::new(
    "attach_started_session",
    "List a session the session started in /attach and follow it from there",
    DEFAULT_SIZE,
    ATTACH_STARTED_SESSION_STEPS,
    /*smoke*/ false,
);

/// The daemon config, with a budget of one agent at a time.
fn one_agent_at_a_time(home: &IsolatedHome) -> Result<()> {
    super::daemon_resume::write_daemon_config(home)?;
    let config = std::fs::read_to_string(&home.config_path)?;
    let capped = config.replacen("[behavior]\n", "[behavior]\nagent_concurrency = 1\n", 1);
    anyhow::ensure!(capped != config, "the daemon config has no [behavior]");
    Ok(std::fs::write(&home.config_path, capped)?)
}

/// Clicks the rail row of the started session that waits for a slot, once
/// the other one works. Until then either may say `queued`, also the one
/// that is about to get the slot.
fn click_queued_session(harness: &mut PtyHarness) -> Result<()> {
    let row_of = |screen: &ScreenModel| {
        let rows = screen.rows_text();
        let row_in = |state: &str| {
            rows.iter()
                .position(|line| line.contains("◉") && line.contains(state))
        };
        row_in("working").and(row_in("queued"))
    };
    harness.wait_for_screen("the queued session's rail row", STREAM, |screen| {
        row_of(screen).is_some()
    })?;
    let row = row_of(harness.screen()).expect("waited for the row") as u16 + 1;
    harness.mouse(MouseButton::Left, 3, row, true)?;
    harness.mouse(MouseButton::Left, 3, row, false)
}

/// Waits until the activity line reads `queued` after its spinner, and
/// nothing more: a turn that waits in line has no clock.
fn wait_for_queued_line(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("a queued activity line", STREAM, |screen| {
        screen.rows_text().iter().any(|line| {
            line.trim()
                .split_once(' ')
                .is_some_and(|(spinner, label)| spinner.chars().count() == 1 && label == "queued")
        })
    })
}

// Covers: a session followed while its turn waits for a slot says so on its
// activity line, as its rail row did, rather than that it starts.
// Owner: interactive TUI as a daemon client.
pub(super) const QUEUED_SESSION_SCENARIO: Scenario = Scenario::new(
    "queued_session",
    "Follow a session whose turn waits for a slot and see it is queued",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("start_two_sessions"),
        // Nothing releases the first, so it keeps the only slot.
        Step::SubmitText(
            r#"fixture sessions call [{"action":"new","workspace":"$WORKSPACE","prompt":"fixture gated reply"},{"action":"new","workspace":"$WORKSPACE","prompt":"fixture gated reply"}]"#,
        ),
        // Following one waits for this turn to end.
        Step::WaitText {
            text: "sessions calls complete: 2",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        Step::Phase("follow_the_queued_one"),
        Step::Custom(click_queued_session),
        Step::Custom(wait_for_queued_line),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(one_agent_at_a_time)
.with_env(&[("OPENAI_API_KEY", "sk-test-matrix")]);
