//! A steer the turn read while the TUI was stopped, as by Ctrl+Z in the
//! external editor, for longer than the daemon buffers events.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};

use super::{release_fixture, DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    harness::PtyHarness,
    scenario::{Scenario, Step},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "steer_after_reset",
    "A steer the turn read while the TUI was stopped shows as read, once",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("steer"),
        Step::SubmitText("fixture long steering"),
        Step::WaitText {
            text: "long turn waiting for steering",
            timeout: STREAM,
        },
        Step::SubmitText(STEER),
        Step::WaitText {
            text: "current run",
            timeout: STREAM,
        },
        Step::Phase("stopped"),
        Step::Custom(finish_the_turn_while_stopped),
        Step::Phase("back"),
        Step::WaitText {
            text: STEER_REPLY,
            timeout: STREAM,
        },
        Step::WaitTextGone {
            text: "current run",
            timeout: STREAM,
        },
        // Only an empty message box shows its hint.
        Step::WaitText {
            text: "Type a message",
            timeout: STREAM,
        },
        Step::Phase("not_sent"),
        // Had the steer been sent again, its turn would come before this one.
        Step::SubmitText("after the steer"),
        Step::WaitText {
            text: "fixture response: after the steer",
            timeout: STREAM,
        },
        Step::Custom(assert_steer_ran_once),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
);

const STEER: &str = "fixture steer detail";
const STEER_REPLY: &str = "steering applied exactly once: fixture steer detail";

/// Stops the TUI, lets the turn read the steer and end, and continues the TUI.
fn finish_the_turn_while_stopped(harness: &mut PtyHarness) -> Result<()> {
    let pid = harness.child_pid().context("the TUI has no pid")?;
    let pid = libc::pid_t::try_from(pid)?;
    let mut status = 0;
    // SAFETY: `pid` is our running child, which nothing else waits for now;
    // `WUNTRACED` returns once it stopped, without reaping it.
    let stopped = unsafe {
        libc::kill(pid, libc::SIGSTOP) == 0
            && libc::waitpid(pid, &mut status, libc::WUNTRACED) == pid
            && libc::WIFSTOPPED(status)
    };
    ensure!(stopped, "the TUI did not stop: wait status {status}");
    let ended = release_fixture(harness, ".rho-fixture-release-long-steering")
        .and_then(|()| wait_for_job_completed(harness));
    // SAFETY: as above.
    unsafe { libc::kill(pid, libc::SIGCONT) };
    ended
}

/// Waits until the daemon records the session's turn as completed, which it
/// does once the turn saved.
fn wait_for_job_completed(harness: &mut PtyHarness) -> Result<()> {
    let jobs = harness
        .working_directory()
        .and_then(Path::parent)
        .context("the scenario has no sandbox")?
        .join("home/.rho/daemon/jobs");
    let completed = || {
        std::fs::read_dir(&jobs).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                std::fs::read(entry.path())
                    .ok()
                    .and_then(|job| serde_json::from_slice::<serde_json::Value>(&job).ok())
                    .is_some_and(|job| job["state"]["ended"] == "completed")
            })
        })
    };
    let started = Instant::now();
    while !completed() {
        ensure!(
            started.elapsed() < Duration::from_secs(60),
            "the turn never completed while the TUI was stopped"
        );
        harness.pump(Duration::from_millis(20));
    }
    Ok(())
}

fn assert_steer_ran_once(harness: &mut PtyHarness) -> Result<()> {
    let rows = harness.screen().rows_text();
    let replies = rows.iter().filter(|row| row.contains(STEER_REPLY)).count();
    ensure!(
        replies == 1,
        "the steer ran {replies} times:\n{}",
        harness.screen().debug_dump()
    );
    Ok(())
}
