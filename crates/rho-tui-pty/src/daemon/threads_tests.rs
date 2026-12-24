use std::{sync::mpsc, thread};

use super::describe;

// Covers: the report on a daemon that won't exit leaves out the thread that
// holds it up, because the platform's collection broke.
// Owner: PTY harness (daemon teardown).
#[test]
fn a_blocked_thread_is_in_the_report() {
    // Within the 15 bytes Linux keeps of a thread's name.
    const NAME: &str = "held-by-a-gate";
    let (blocking, blocked) = mpsc::channel();
    let (gate, wait) = mpsc::channel::<()>();
    let thread = thread::Builder::new()
        .name(NAME.to_owned())
        .spawn(move || {
            blocking.send(()).unwrap();
            let _ = wait.recv();
        })
        .unwrap();
    blocked.recv().unwrap();

    let report = describe(std::process::id());

    drop(gate);
    thread.join().unwrap();
    assert!(report.contains(NAME), "{report}");
}
