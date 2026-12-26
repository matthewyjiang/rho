//! Two TUIs of one daemon: what each says when the other's session calls
//! the person, or is deleted.

use std::path::PathBuf;

use rho_protocol::{methods::SessionDelete, DeleteWork, SessionDeleteParams};
use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

use super::seen_state::OtherClient;

const WAIT: WaitTimeout = WaitTimeout::secs(30, "the other session's call");
const FOCUS_LOST: &[u8] = b"\x1b[O";
const FOCUS_GAINED: &[u8] = b"\x1b[I";

fn sent(message: &str) -> Vec<u8> {
    format!("\x1b]9;rho: {message} · Fixture session title\x07").into_bytes()
}

// Covers: a session that asks, then finishes, shows as a count in the TUI
// of another session, the terminal that shows it is notified and the other
// is not, and the window's title carries the count of those that ask and is
// given back on exit.
// Owner: interactive TUI event loop, as one of several daemon clients.
#[test]
fn a_session_calls_in_every_tui_and_notifies_once() {
    let home = IsolatedHome::new().unwrap();
    let size = PtySize { rows: 24, cols: 60 };
    // Ghostty speaks OSC 9, so a notification is a sequence the raw stream
    // holds.
    let plan = RhoLaunchPlan::matrix(PathBuf::from(env!("CARGO_BIN_EXE_rho")), &home, size)
        .with_env("TERM_PROGRAM", "ghostty");
    let mut here = PtyHarness::spawn_named(&plan, "session_calls_here").unwrap();
    here.wait_for_text("gpt-5.5", WAIT).unwrap();
    here.submit_text("one").unwrap();
    here.wait_for_text("session titled:", WAIT).unwrap();
    let mut there = PtyHarness::spawn_named(&plan, "session_calls_there").unwrap();
    there.wait_for_text("gpt-5.5", WAIT).unwrap();
    there.submit_text("two").unwrap();
    there.wait_for_text("session titled:", WAIT).unwrap();
    here.inject_bytes(FOCUS_LOST).unwrap();
    there.inject_bytes(FOCUS_LOST).unwrap();

    there.submit_text("fixture questionnaire").unwrap();
    here.wait_for_text("─ 1 needs you · Ctrl+T ─", WAIT)
        .unwrap();
    for tui in [&mut here, &mut there] {
        tui.wait_for_raw_sequence_occurrences(b"\x1b]2;(1) Fixture session title\x07", 1, WAIT)
            .unwrap();
    }
    there
        .wait_for_raw_sequence_occurrences(&sent("waiting for your answers"), 1, WAIT)
        .unwrap();

    there.wait_for_text("Enter", WAIT).unwrap();
    there.inject_key(&Key::Enter).unwrap();
    here.wait_for_text("─ 1 done · Ctrl+T ─", WAIT).unwrap();
    there
        .wait_for_raw_sequence_occurrences(&sent("turn finished"), 1, WAIT)
        .unwrap();

    // A call elsewhere is told at most twice as long after it starts as one
    // of the open session: after two of its own, one from there is overdue.
    for turns in 1..=2 {
        here.submit_text("more").unwrap();
        here.wait_for_raw_sequence_occurrences(&sent("turn finished"), turns, WAIT)
            .unwrap();
    }
    assert_eq!(here.raw_sequence_occurrences(b"\x1b]9;"), 2);
    assert_eq!(there.raw_sequence_occurrences(b"\x1b]9;"), 2);

    assert_eq!(here.quit_with_exit_command().unwrap(), 0);
    here.assert_raw_contains(b"\x1b]2;\x07\x1b[23;2t").unwrap();
    assert_eq!(there.quit_with_exit_command().unwrap(), 0);
}

// Covers: a daemon that is stopped leaves no count behind, in a TUI with an
// open session and in one that never sent a prompt, and neither starts the
// daemon again to go on counting.
// Owner: the job follow of an interactive TUI, as a daemon client.
#[test]
fn a_stopped_daemon_stays_stopped_and_nothing_calls() {
    let home = IsolatedHome::new().unwrap();
    let size = PtySize { rows: 24, cols: 80 };
    let rho = env!("CARGO_BIN_EXE_rho");
    let plan = RhoLaunchPlan::matrix(PathBuf::from(rho), &home, size);
    let mut opened = PtyHarness::spawn_named(&plan, "session_calls_opened").unwrap();
    opened.wait_for_text("gpt-5.5", WAIT).unwrap();
    opened.submit_text("one").unwrap();
    opened.wait_for_text("fixture response: one", WAIT).unwrap();
    let mut draft = PtyHarness::spawn_named(&plan, "session_calls_draft").unwrap();
    draft.wait_for_text("gpt-5.5", WAIT).unwrap();
    let mut other = PtyHarness::spawn_named(&plan, "session_calls_other").unwrap();
    other.wait_for_text("gpt-5.5", WAIT).unwrap();
    other.inject_bytes(FOCUS_LOST).unwrap();
    other.submit_text("two").unwrap();
    for tui in [&mut opened, &mut draft] {
        tui.wait_for_text("─ 1 done · Ctrl+T ─", WAIT).unwrap();
    }
    assert_eq!(other.quit_with_exit_command().unwrap(), 0);

    let stopped = home.command(rho).args(["daemon", "stop"]).output().unwrap();
    assert!(stopped.status.success(), "{stopped:?}");
    for tui in [&mut opened, &mut draft] {
        tui.wait_for_text_gone("1 done", WAIT).unwrap();
        tui.inject_bytes(FOCUS_LOST).unwrap();
        tui.inject_bytes(FOCUS_GAINED).unwrap();
        assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
    }
    assert_eq!(home.daemon_pid(), None);
}

// Covers: a session another client deletes ends in the TUI that has it open,
// which says so and gives a message for it back, and calls no more in another
// TUI, whose terminal gets no focus or key meanwhile.
// Owner: interactive TUI event loop, as one of several daemon clients.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_another_client_deletes_ends_and_calls_no_more() {
    let home = IsolatedHome::new().unwrap();
    let size = PtySize { rows: 24, cols: 80 };
    let plan = RhoLaunchPlan::matrix(PathBuf::from(env!("CARGO_BIN_EXE_rho")), &home, size);
    let mut open = PtyHarness::spawn_named(&plan, "deleted_open").unwrap();
    open.wait_for_text("gpt-5.5", WAIT).unwrap();
    open.inject_bytes(FOCUS_LOST).unwrap();
    open.submit_text("one").unwrap();
    open.wait_for_text("fixture response: one", WAIT).unwrap();
    let mut other = PtyHarness::spawn_named(&plan, "deleted_other").unwrap();
    other.wait_for_text("─ 1 done · Ctrl+T ─", WAIT).unwrap();

    let client = OtherClient::connect(&home).await;
    let session = client.jobs.jobs.iter().find_map(|job| job.session.clone());
    let params = SessionDeleteParams {
        session: session.expect("the open session's job is listed"),
        unless_attached: false,
        work: DeleteWork::Refuse,
    };
    client
        .client
        .request::<SessionDelete>(&params)
        .await
        .unwrap();

    open.wait_for_text("the session was deleted", WAIT).unwrap();
    other.wait_for_text_gone("1 done", WAIT).unwrap();
    open.submit_text("two").unwrap();
    open.wait_for_screen("the message given back", WAIT, |screen| {
        let shown = screen.contents();
        shown.contains("could not send the prompt") && shown.contains("> two")
    })
    .unwrap();
    open.inject_key(&Key::Ctrl('c')).unwrap();
    open.wait_for_text_gone("> two", WAIT).unwrap();
    for tui in [&mut open, &mut other] {
        assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
    }
}
