//! The TUI and `rho attach` tell the daemon when the person saw the session
//! (`rho/session/seen`), as another client of the daemon reads it.

use std::path::PathBuf;

use rho_protocol::SessionSeen;
use rho_tui_pty::{IsolatedHome, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

use super::seen_state::{seen, OtherClient};

const WAIT: WaitTimeout = WaitTimeout::secs(20, "the turn's reply");
const FOCUS_LOST: &[u8] = b"\x1b[O";
const FOCUS_GAINED: &[u8] = b"\x1b[I";

/// Whether a turn after `last` ended: the followed jobs still say how the
/// turn before ended until the daemon's change arrives.
fn ended_after(last: SessionSeen) -> impl Fn(SessionSeen) -> bool {
    move |seen| seen.turn_ended_at_ms.is_some() && seen.turn_ended_at_ms != last.turn_ended_at_ms
}

// Covers: the TUI says the session was seen when its turn ends in a focused
// terminal, when the focus returns after a turn ended without it, and when a
// session left unseen opens again. Without this, other clients list what the
// person already read as unread.
// Owner: interactive TUI event loop, as a daemon client. That an unfocused
// terminal has not seen it is the notifier's unit test: a wrong call would
// come after any point this test could check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_session_is_seen_when_the_person_looks_at_it() {
    let home = IsolatedHome::new().unwrap();
    let size = PtySize {
        rows: 28,
        cols: 100,
    };
    let plan = RhoLaunchPlan::matrix(PathBuf::from(env!("CARGO_BIN_EXE_rho")), &home, size);
    let mut tui = PtyHarness::spawn_named(&plan, "session_seen").unwrap();
    tui.wait_for_text("gpt-5.5", WAIT).unwrap();
    tui.submit_text("one").unwrap();
    tui.wait_for_text("fixture response: one", WAIT).unwrap();
    let mut other = OtherClient::connect(&home).await;
    let one = other.seen_once("seen in a focused terminal", seen).await;

    tui.inject_bytes(FOCUS_LOST).unwrap();
    tui.submit_text("two").unwrap();
    tui.wait_for_text("fixture response: two", WAIT).unwrap();
    // The turn's receipt shows once the TUI took its end.
    wait_for_receipts(&mut tui, 2);
    let two = other.seen_once("at rest again", ended_after(one)).await;
    tui.inject_bytes(FOCUS_GAINED).unwrap();
    other.seen_once("seen once the focus returned", seen).await;

    tui.inject_bytes(FOCUS_LOST).unwrap();
    tui.submit_text("three").unwrap();
    tui.wait_for_text("fixture response: three", WAIT).unwrap();
    wait_for_receipts(&mut tui, 3);
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
    other.seen_once("at rest again", ended_after(two)).await;
    let mut tui =
        PtyHarness::spawn_named(&plan.with_arg("--continue"), "session_seen_reopened").unwrap();
    tui.wait_for_text("fixture response: three", WAIT).unwrap();
    other.seen_once("seen once opened again", seen).await;
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
}

// Covers: a session read to its turn's end in `rho attach` stayed unread for
// other clients; it is seen on a terminal, and not when the output goes to a
// pipe, where nobody may look.
// Owner: rho attach CLI, as a daemon client. Only a real terminal shows it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rho_attach_sees_the_session_only_on_a_terminal() {
    let home = IsolatedHome::new().unwrap();
    let rho = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    let started = home
        .command(&rho)
        .env("RHO_TUI_TEST_MODE", "matrix")
        .args(["run", "--detach", "one"])
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let session = String::from_utf8(started.stdout).unwrap();
    let mut other = OtherClient::connect(&home).await;
    let ended = ended_after(SessionSeen::default());
    other.seen_once("at rest", ended).await;

    let args = ["attach", session.trim()];
    let piped = home.command(&rho).args(args).output().unwrap();
    assert!(piped.status.success(), "{piped:?}");
    // It exits after the daemon answered what it asked.
    let mut other = OtherClient::connect(&home).await;
    let after_pipe = other.seen_once("listed", |_| true).await;
    assert!(after_pipe.ended_unseen(), "{after_pipe:?}");

    let size = PtySize {
        rows: 28,
        cols: 100,
    };
    let env = home.command_env();
    let cwd = Some(home.workspace.as_path());
    let mut attach =
        PtyHarness::spawn_command(&rho, &args, size, &env, cwd, "attach_seen").unwrap();
    assert_eq!(attach.wait_for_exit(WAIT).unwrap(), 0);
    other.seen_once("seen in rho attach", seen).await;
}

fn wait_for_receipts(tui: &mut PtyHarness, turns: usize) {
    tui.wait_for_screen("each turn's receipt", WAIT, |screen| {
        screen.contents().matches("Worked for").count() >= turns
    })
    .unwrap();
}
