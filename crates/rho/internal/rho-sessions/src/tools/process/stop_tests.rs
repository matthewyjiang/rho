use super::super::{
    types::{KeepWarm, ProcessLimits, State},
    ProcessRole,
};
use super::*;
use pretty_assertions::assert_eq;

/// Bounds each wait on a real process event; a hang fails.
const TRIPWIRE: Duration = Duration::from_secs(15);

/// Starts a program that leaves the process group, and so holds the output
/// open past the kill until the test's end of it is gone.
#[cfg(target_os = "linux")]
const LEAVES_OUTPUT_OPEN: &str = "setsid sh -c 'while echo ready; do sleep 0.05; done' & wait";

#[cfg(unix)]
async fn start(manager: &ProcessManager, command: &str) -> String {
    manager
        .start_as(
            command.into(),
            std::path::Path::new("."),
            /*timeout*/ None,
            ProcessRole::Task {
                keep_warm: KeepWarm::Off,
            },
        )
        .await
        .unwrap()
        .process_id
}

/// Starts `command` and reads its output up to the `ready` it prints.
#[cfg(unix)]
async fn start_ready(manager: &ProcessManager, command: &str) -> String {
    let id = start(manager, command).await;
    let read = manager.poll(&id, /*cursor*/ None, TRIPWIRE).await.unwrap();
    assert!(output(&read).starts_with("ready\n"));
    id
}

/// What it wrote to stdout; a shell notes a killed child on stderr.
#[cfg(unix)]
fn output(snapshot: &Snapshot) -> String {
    let chunks = snapshot.chunks.iter();
    chunks
        .filter(|chunk| chunk.stream == Stream::Stdout)
        .map(|chunk| chunk.text.as_str())
        .collect()
}

#[cfg(unix)]
fn ended(stopped: Stopped) -> StopEnd {
    match stopped {
        Stopped::Ended(end) => end,
        Stopped::Requested | Stopped::StillRunning(_) => panic!("the stop didn't see the end"),
    }
}

// Covers: a stop answers with how the process really ended and only the
// output no poll returned, and that exit is never pending for a turn, not
// even as it is published.
// Owner: process stop
#[cfg(unix)]
#[tokio::test]
async fn a_stop_answers_with_the_end_and_nothing_else_tells_it() {
    let cases = [
        // Ends on the first signal.
        ("echo ready; exec sleep 300", TRIPWIRE, None, Some(15), ""),
        // Cleans up after it.
        (
            "trap 'echo bye; exit 3' TERM; echo ready; while :; do sleep 0.01; done",
            TRIPWIRE,
            Some(3),
            None,
            "bye\n",
        ),
        // Ignores it, as its child does, and is killed.
        (
            "trap '' TERM; echo ready; sleep 300 & wait",
            Duration::from_millis(50),
            None,
            Some(9),
            "",
        ),
    ];
    for (command, grace, exit_code, signal, unread) in cases {
        let manager = ProcessManager::new(ProcessLimits::default());
        let id = start_ready(&manager, command).await;
        let exited = manager.notified_owned();
        let (stopped, pending) = tokio::join!(
            manager.stop_and_wait(
                &id,
                grace,
                2 * TRIPWIRE,
                /*max_output_bytes*/ usize::MAX
            ),
            async {
                exited.await;
                manager.has_pending_notification()
            }
        );
        let end = ended(stopped.unwrap());
        assert_eq!(
            (
                end.snapshot.state,
                end.snapshot.exit_code,
                end.signal,
                output(&end.snapshot).as_str(),
                end.left_out_from,
            ),
            (State::Terminated, exit_code, signal, unread, None),
            "{command}"
        );
        assert!(!pending, "{command}");
        assert!(manager.take_notifications().is_empty(), "{command}");
    }
}

// Covers: a process that exited before the stop reached its supervisor is
// answered as exited, with its code, never as stopped.
// Owner: process supervisor
#[cfg(unix)]
#[tokio::test]
async fn an_exit_just_before_the_stop_keeps_its_real_state() {
    // The supervisor sees both at once and picks at random, so once is not
    // enough to catch it picking the stop.
    for _ in 0..8 {
        let manager = ProcessManager::new(ProcessLimits::default());
        let dir = tempfile::tempdir().unwrap();
        let gate = dir.path().join("gate");
        let gate_path = std::ffi::CString::new(gate.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(gate_path.as_ptr(), 0o600) }, 0);
        let id = start(&manager, &format!("echo $$ > {}; exit 3", gate.display())).await;
        // Blocks the only runtime thread, so the supervisor can't look
        // between the exit and the stop.
        let pid = std::fs::read_to_string(&gate).unwrap();
        wait_until_exited(pid.trim().parse().unwrap());
        let stopped = manager
            .stop_and_wait(
                &id,
                Duration::ZERO,
                TRIPWIRE,
                /*max_output_bytes*/ usize::MAX,
            )
            .await;
        let end = ended(stopped.unwrap());
        assert_eq!(
            (end.snapshot.state, end.snapshot.exit_code, end.signal),
            (State::Exited, Some(3), None)
        );
        assert!(manager.take_notifications().is_empty());
    }
}

/// Blocks until child `pid` has exited, leaving it to be reaped.
#[cfg(unix)]
fn wait_until_exited(pid: libc::id_t) {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    let flags = libc::WEXITED | libc::WNOWAIT;
    let waited = unsafe { libc::waitid(libc::P_PID, pid, info.as_mut_ptr(), flags) };
    assert_eq!(waited, 0, "{}", std::io::Error::last_os_error());
}

// Covers: a stop that runs out of time, or whose call is cancelled, leaves
// the exit to be told once, like any other.
// Owner: process stop
// Linux: only it has `setsid`.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unanswered_stop_leaves_the_exit_to_be_told() {
    for cancelled in [false, true] {
        let manager = ProcessManager::new(ProcessLimits::default());
        let id = start_ready(&manager, LEAVES_OUTPUT_OPEN).await;
        if cancelled {
            let stop = manager.stop_and_wait(
                &id,
                Duration::ZERO,
                TRIPWIRE,
                /*max_output_bytes*/ usize::MAX,
            );
            tokio::pin!(stop);
            assert!(futures_util::poll!(&mut stop).is_pending());
        } else {
            let stopped = manager
                .stop_and_wait(
                    &id,
                    Duration::ZERO,
                    Duration::ZERO,
                    /*max_output_bytes*/ usize::MAX,
                )
                .await;
            assert!(matches!(stopped, Ok(Stopped::StillRunning(_))));
            manager.stop(&id, Duration::ZERO).await.unwrap();
        }
        assert!(!manager.has_pending_notification());

        if cancelled {
            manager.stop(&id, Duration::ZERO).await.unwrap();
        }
        let told = tokio::time::timeout(TRIPWIRE, async {
            loop {
                let exited = manager.notified_owned();
                let told = manager.take_notifications();
                if !told.is_empty() {
                    break told;
                }
                exited.await;
            }
        })
        .await
        .unwrap();
        let told: Vec<_> = told.iter().map(|told| told.state).collect();
        assert_eq!(told, [State::Terminated]);
        assert!(manager.take_notifications().is_empty());
    }
}

// Covers: two stops at once are both answered with the end, one after it is
// refused, and none of them leaves the exit to be told.
// Owner: process stop
#[cfg(unix)]
#[tokio::test]
async fn stops_at_once_share_the_end() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let id = start_ready(&manager, "echo ready; exec sleep 300").await;
    let stop = || {
        manager.stop_and_wait(
            &id,
            TRIPWIRE,
            2 * TRIPWIRE,
            /*max_output_bytes*/ usize::MAX,
        )
    };
    let (first, second) = tokio::join!(stop(), stop());
    for stopped in [first, second] {
        assert_eq!(ended(stopped.unwrap()).snapshot.state, State::Terminated);
    }
    assert_eq!(stop().await.err().as_deref(), Some("process has exited"));
    assert!(!manager.has_pending_notification());
}

// Covers: a stop answers although a program that left the process group holds
// the output open, and says that.
// Owner: process supervisor
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_stop_gives_up_on_output_left_open() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let id = start_ready(&manager, LEAVES_OUTPUT_OPEN).await;
    let stopped = manager
        .stop_and_wait(
            &id,
            Duration::ZERO,
            TRIPWIRE,
            /*max_output_bytes*/ usize::MAX,
        )
        .await;
    let end = ended(stopped.unwrap());
    assert_eq!(end.snapshot.state, State::Terminated);
    assert!(end.snapshot.terminal_detail.is_some());
}

// Covers: a timeout too ends a process whose output is left open, also when
// the process has exited by itself before.
// Owner: process supervisor
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_timeout_gives_up_on_output_left_open() {
    const EXITS: &str = "setsid sh -c 'touch in; while echo ready; do sleep 0.05; done' & until [ -e in ]; do sleep 0.01; done";
    for (command, state) in [
        (LEAVES_OUTPUT_OPEN, State::TimedOut),
        (EXITS, State::Exited),
    ] {
        let manager = ProcessManager::new(ProcessLimits::default());
        let dir = tempfile::tempdir().unwrap();
        let timeout = Some(4 * TRIPWIRE);
        let started = manager.start(command.into(), dir.path(), timeout);
        let id = started.await.unwrap().process_id;
        let read = manager.poll(&id, /*cursor*/ None, TRIPWIRE).await.unwrap();
        assert!(output(&read).starts_with("ready\n"));
        let record = manager.get(&id).unwrap();
        while state == State::Exited && record.lock().unwrap().exited_at.is_none() {
            tokio::task::yield_now().await;
        }
        let ended = manager.notified_owned();
        // The clock jumps to each timer once the runtime idles.
        tokio::time::pause();
        ended.await;
        tokio::time::resume();
        let told = manager.take_notifications();
        assert_eq!(told[0].state, state);
        assert!(told[0].terminal_detail.is_some());
    }
}

// Covers: output over the budget keeps the end of each stream, cut at a
// character, and a secret is masked whole before the cut.
// Owner: process stop
#[test]
fn output_over_the_budget_keeps_its_ends() {
    /// Masks one secret.
    #[derive(Debug)]
    struct Mask;
    impl ToolTextFilter for Mask {
        fn filter<'a>(&self, text: &'a str) -> std::borrow::Cow<'a, str> {
            text.replace("hunter2", "***").into()
        }
    }
    let chunk = |cursor, stream, text: &str| Chunk {
        cursor,
        stream,
        text: text.into(),
    };
    let (out, err) = (Stream::Stdout, Stream::Stderr);
    let unread = [
        chunk(4, out, "aé hun"),
        chunk(5, err, "error"),
        chunk(6, out, "ter2 bcd"),
    ];
    // Whole, stdout is "aé *** bcd", 11 bytes, and stderr has 5.
    let cases = [
        (16, "aé *** bcd", "error", false),
        (14, " *** bcd", "error", true),
        (15, "é *** bcd", "error", true),
        (8, " bcd", "rror", true),
    ];
    for (budget, stdout, stderr, cut) in cases {
        assert_eq!(
            keep_ends(&unread, &Mask, budget),
            (vec![chunk(6, out, stdout), chunk(5, err, stderr)], cut),
            "{budget}"
        );
    }
}

// Covers: a service's exit wakes no session, so its stop doesn't wait, and
// the exit still arrives with the next turn.
// Owner: process tool
#[tokio::test]
async fn a_service_stop_answers_at_once_and_its_exit_is_told() {
    use rho_tools::tool::{Tool as _, ToolContext};
    let manager = ProcessManager::new(ProcessLimits::default());
    let command = if cfg!(windows) {
        "Start-Sleep -Seconds 300"
    } else {
        "sleep 300"
    };
    let here = std::path::Path::new(".");
    let service = manager.start_as(
        command.into(),
        here,
        /*timeout*/ None,
        ProcessRole::Service,
    );
    let id = service.await.unwrap().process_id;
    let exited = manager.notified_owned();
    let answer = super::super::Process::new(manager.clone())
        .call(
            serde_json::json!({"action": "stop", "process_id": id}),
            ToolContext {
                cwd: here.into(),
                max_output_bytes: usize::MAX,
            },
            "stop".into(),
        )
        .await
        .unwrap();
    assert_eq!(answer.content, format!("process_id: {id}\nstop requested"));
    tokio::time::timeout(TRIPWIRE, exited).await.unwrap();
    assert_eq!(manager.take_notifications().len(), 1);
}
