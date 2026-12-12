use std::{
    panic,
    process::{Command, Stdio},
};

use super::reap;

// Covers: a child still blocked after lock release must be killed, reaped and reported.
// Owner: Unix sandbox teardown.
#[test]
fn a_child_blocked_on_its_open_pipe_fails_teardown_and_is_reaped() {
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let result = panic::catch_unwind(|| {
        reap(
            pid,
            #[cfg(target_os = "macos")]
            crate::daemon::observe::Trace::new(pid),
        );
    });
    let already_reaped = child
        .try_wait()
        .is_err_and(|error| error.raw_os_error() == Some(libc::ECHILD));
    if !already_reaped {
        drop(child.stdin.take());
        let _ = child.wait();
    }
    assert!(result.is_err() && already_reaped);
}
