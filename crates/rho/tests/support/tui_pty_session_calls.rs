//! Two TUIs of one daemon: what each says when the other's session calls
//! the person.

use std::path::PathBuf;

use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

const WAIT: WaitTimeout = WaitTimeout::secs(30, "the other session's call");
const FOCUS_LOST: &[u8] = b"\x1b[O";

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
    here.wait_for_text("─ 1 needs you ─", WAIT).unwrap();
    for tui in [&mut here, &mut there] {
        tui.wait_for_raw_sequence_occurrences(b"\x1b]2;(1) Fixture session title\x07", 1, WAIT)
            .unwrap();
    }
    there
        .wait_for_raw_sequence_occurrences(&sent("waiting for your answers"), 1, WAIT)
        .unwrap();

    there.wait_for_text("Enter", WAIT).unwrap();
    there.inject_key(&Key::Enter).unwrap();
    here.wait_for_text("─ 1 done ─", WAIT).unwrap();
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
