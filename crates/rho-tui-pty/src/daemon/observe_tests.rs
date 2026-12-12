use std::process::{Command, Stdio};

use super::Trace;
use crate::daemon::{poll_until, DAEMON_TEARDOWN_TIMEOUT};

// Covers: NOTE_EXIT sees normal exit independently of the parent's wait.
// Owner: macOS diagnostic observer.
#[test]
fn exit_notification_before_reap() {
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let mut trace = Trace::new(pid);
    let before = trace.exit;
    drop(child.stdin.take());
    let observed = poll_until(DAEMON_TEARDOWN_TIMEOUT, || {
        trace.sample(pid, "before waitpid");
        trace.exit.is_some()
    });
    if !observed {
        let _ = child.kill();
    }
    let status = child.wait().unwrap();
    trace.report();
    assert!(before.is_none() && observed && status.success());
}
