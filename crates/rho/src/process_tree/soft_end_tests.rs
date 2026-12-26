use pretty_assertions::assert_eq;

use super::*;
use crate::process_tree::process_is_running;
#[cfg(target_os = "linux")]
use crate::process_tree::signal_group;

/// Runs `script`, which writes a line to its standard input, a pipe, once it
/// is ready, and cuts it short then. What it wrote, and how it ended.
async fn cut_once_ready(script: &str) -> (Vec<u8>, Option<Output>) {
    let (says, mut heard) = tokio::net::unix::pipe::pipe().unwrap();
    let says = says.into_blocking_fd().unwrap();
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]).stdin(Stdio::from(says));
    let mut said = Vec::new();
    let ended = output_until(&mut command, LeftRunning::Stays, async {
        while !said.ends_with(b"\n") {
            heard.read_buf(&mut said).await.unwrap();
        }
    })
    .await
    .unwrap();
    (said, ended)
}

// Covers: a command cut short gets to clean up after itself, as git removes
// its locks; one that doesn't end when asked is killed, and so is what it
// started, rather than waited for.
// Owner: process tree (ending a command that is asked first)
#[tokio::test]
async fn a_command_cut_short_is_asked_to_end_then_killed() {
    let home = tempfile::TempDir::new().unwrap();
    let lock = home.path().join("index.lock");
    let cleans = format!(
        "trap 'echo cleaning up; rm \"{0}\"; exit' TERM; touch \"{0}\"; echo ready >&0; while :; do sleep 0.01; done",
        lock.display()
    );
    let (_, ended) = cut_once_ready(&cleans).await;
    assert!(ended.is_none());
    assert!(!lock.exists());

    let (pids, ended) =
        cut_once_ready("trap '' TERM; sleep 1000 & echo $$ $! >&0; wait; sleep 1000").await;
    assert!(ended.is_none());
    let pids = String::from_utf8(pids).unwrap();
    let running: Vec<_> = pids
        .split_whitespace()
        .filter(|pid| process_is_running(pid.parse().unwrap()))
        .collect();
    assert_eq!(running, Vec::<&str>::new());
}

// Covers: a command that ends by itself leaves what it started running, as a
// hook's background process, or not, as the caller asked.
// Owner: process tree (ending a command that is asked first)
#[tokio::test]
async fn what_a_command_leaves_running_stays_or_ends_as_asked() {
    for left in [LeftRunning::Stays, LeftRunning::Ends] {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 1000 >/dev/null 2>&1 & echo $!"]);
        let output = output_until(&mut command, left, std::future::pending()).await;
        let pid = String::from_utf8(output.unwrap().unwrap().stdout).unwrap();
        let pid: i32 = pid.trim().parse().unwrap();

        match left {
            LeftRunning::Stays => {
                assert!(process_is_running(pid));
                // SAFETY: kill takes no pointers; it is this test's own.
                assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
            }
            LeftRunning::Ends => {
                let ended = async {
                    while process_is_running(pid) {
                        // timing-ok: poll interval; the timeout bounds it
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                };
                let tripwire = std::time::Duration::from_secs(20);
                tokio::time::timeout(tripwire, ended)
                    .await
                    .expect("it still runs");
            }
        }
    }
}

// Covers: a process that ended but that nobody waits for, as an orphan in a
// container whose PID 1 waits for none, does not count as running, or each
// stop there would take all the time it may.
// Owner: process tree (ending a command that is asked first)
#[cfg(target_os = "linux")]
#[test]
fn an_ended_process_nobody_waits_for_does_not_run() {
    use std::os::unix::process::CommandExt as _;

    let mut child = std::process::Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let group = Some(child.id());
    assert!(unix::group_runs(group));

    drop(child.stdin.take());
    // SAFETY: `ended` outlives the call. `WNOWAIT` leaves the child unwaited.
    let waited = unsafe {
        let mut ended = std::mem::zeroed();
        libc::waitid(
            libc::P_PID,
            child.id(),
            &raw mut ended,
            libc::WEXITED | libc::WNOWAIT,
        )
    };
    assert_eq!(waited, 0);
    assert_eq!(
        (signal_group(group, 0), unix::group_runs(group)),
        (true, false)
    );
    child.wait().unwrap();
}
