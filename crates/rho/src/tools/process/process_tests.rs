use super::types::{terminal, Stream};
use super::*;
#[cfg(unix)]
use crate::process_tree::process_is_running;
use rho_tools::tool::{Tool, ToolContext, ToolError};
use serde_json::json;
use std::{path::PathBuf, time::Duration};

#[cfg(unix)]
const LONG_RUNNING_COMMAND: &str = "sleep 300";
#[cfg(windows)]
const LONG_RUNNING_COMMAND: &str = "Start-Sleep -Seconds 300";
#[cfg(unix)]
const STDIN_CLOSED_COMMAND: &str = "read input || printf closed";
#[cfg(windows)]
const STDIN_CLOSED_COMMAND: &str = "$input = [Console]::In.ReadToEnd(); if ($input.Length -eq 0) { [Console]::Out.Write('closed') }";
#[cfg(unix)]
const MIXED_OUTPUT_COMMAND: &str = "printf out; printf err >&2";
#[cfg(windows)]
const MIXED_OUTPUT_COMMAND: &str = "[Console]::Out.Write('out'); [Console]::Error.Write('err')";
#[cfg(unix)]
const DELAYED_OUTPUT_COMMAND: &str = "sleep 0.05; printf wake";
#[cfg(windows)]
const DELAYED_OUTPUT_COMMAND: &str = "Start-Sleep -Milliseconds 50; [Console]::Out.Write('wake')";
#[cfg(unix)]
const LARGE_OUTPUT_COMMAND: &str = "head -c 1000000 /dev/zero | tr '\\0' x";
#[cfg(windows)]
const LARGE_OUTPUT_COMMAND: &str = "[Console]::Out.Write('x' * 1000000)";
#[cfg(unix)]
const SUCCESS_COMMAND: &str = "true";
#[cfg(windows)]
const SUCCESS_COMMAND: &str = "exit 0";
#[cfg(unix)]
const OUTPUT_THEN_SLEEP_COMMAND: &str = "printf hello; sleep 300";
#[cfg(windows)]
const OUTPUT_THEN_SLEEP_COMMAND: &str = "[Console]::Out.Write('hello'); Start-Sleep -Seconds 300";

/// How long a test waits on a real process event before failing.
const PROCESS_TRIPWIRE: Duration = Duration::from_secs(15);

async fn eventually(manager: &ProcessManager, id: &str) -> Snapshot {
    let mut cursor = 0;
    loop {
        let snapshot = manager
            .poll(id, Some(cursor), Duration::from_secs(2))
            .await
            .unwrap();
        cursor = snapshot.next_cursor;
        if terminal(snapshot.state) {
            return snapshot;
        }
    }
}

fn tool_context() -> ToolContext {
    ToolContext {
        cwd: PathBuf::from("."),
        max_output_bytes: 1024 * 1024,
    }
}

fn header_field(content: &str, key: &str) -> String {
    let prefix = format!("{key}: ");
    content
        .lines()
        .find_map(|line| line.strip_prefix(&prefix).map(str::to_string))
        .unwrap_or_else(|| panic!("missing {key} in:\n{content}"))
}
#[tokio::test]
async fn process_tool_dispatches_start_poll_and_stop() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let tool = Process::new(manager.clone());
    let started = tool
        .call(
            json!({"action": "start", "command": LONG_RUNNING_COMMAND}),
            tool_context(),
            "start-call".into(),
        )
        .await
        .unwrap();
    let process_id = header_field(&started.content, "process_id");

    let polled = tool
        .call(
            json!({"action": "poll", "process_id": process_id}),
            tool_context(),
            "poll-call".into(),
        )
        .await
        .unwrap();
    assert_eq!(header_field(&polled.content, "state"), "running");

    let stopped = tool
        .call(
            json!({"action": "stop", "process_id": process_id}),
            tool_context(),
            "stop-call".into(),
        )
        .await
        .unwrap();
    // The stop answers with the end, which then starts no turn.
    assert_eq!(header_field(&stopped.content, "state"), "terminated");
    assert!(!manager.has_pending_notification());
}

#[tokio::test]
async fn process_tool_rejects_invalid_action_arguments() {
    let tool = Process::new(ProcessManager::new(ProcessLimits::default()));
    for args in [
        json!({"action": "start"}),
        json!({"action": "poll"}),
        json!({"action": "stop"}),
        json!({"action": "write", "process_id": "unused"}),
    ] {
        assert!(matches!(
            tool.call(args, tool_context(), "call".into()).await,
            Err(ToolError::InvalidArguments(_))
        ));
    }

    let error = tool
        .call(
            json!({"action": "poll", "process_id": "unused", "wait_seconds": 31}),
            tool_context(),
            "call".into(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "wait_seconds must be between 0 and 30");
}

#[tokio::test]
async fn managed_process_stdin_is_closed() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let started = manager
        .start(STDIN_CLOSED_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    eventually(&manager, &started.process_id).await;
    let snapshot = manager
        .poll(&started.process_id, Some(0), Duration::ZERO)
        .await
        .unwrap();

    assert!(snapshot.chunks.iter().any(|chunk| chunk.text == "closed"));
}

#[tokio::test]
async fn captures_streams_and_incremental_cursors() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let started = manager
        .start(MIXED_OUTPUT_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    let done = eventually(&manager, &started.process_id).await;
    let all = manager
        .poll(&started.process_id, Some(0), Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(done.state, State::Exited);
    assert!(all
        .chunks
        .iter()
        .any(|c| c.stream == Stream::Stdout && c.text.contains("out")));
    assert!(all
        .chunks
        .iter()
        .any(|c| c.stream == Stream::Stderr && c.text.contains("err")));
    let empty = manager
        .poll(&started.process_id, Some(all.next_cursor), Duration::ZERO)
        .await
        .unwrap();
    assert!(empty.chunks.is_empty());
}

/// Byte runs, in order.
type Runs = &'static [&'static [u8]];

/// Reads that yield the given byte runs, one per read, then end.
struct Reads(std::collections::VecDeque<&'static [u8]>);

impl tokio::io::AsyncRead for Reads {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if let Some(bytes) = self.0.pop_front() {
            buf.put_slice(bytes);
        }
        std::task::Poll::Ready(Ok(()))
    }
}

/// A UTF-8 sequence a read cuts short waits for the next read, so each
/// forwarded run decodes whole; bytes that are never UTF-8 go at once, and
/// what is left at the end goes as it is.
#[tokio::test]
async fn reader_forwards_runs_whose_utf8_is_whole() {
    // Each case: the runs the reads yield, then the runs forwarded.
    let cases: [(Runs, Runs); 4] = [
        (&[b"a\xE2\x82", b"\xACb"], &[b"a", b"\xE2\x82\xACb"]),
        (&[b"\xFF\xE2", b"\x82\xAC"], &[b"\xFF", b"\xE2\x82\xAC"]),
        (&[b"\xF0\x9F", b"\x98", b"\x80!"], &[b"\xF0\x9F\x98\x80!"]),
        (&[b"a\xE2"], &[b"a", b"\xE2"]),
    ];
    for (reads, expected) in cases {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        supervisor::reader(Stream::Stdout, Reads(reads.iter().copied().collect()), tx).await;
        let mut forwarded = Vec::new();
        while let Some((_, bytes)) = rx.recv().await {
            forwarded.push(bytes);
        }
        assert_eq!(forwarded, expected, "{reads:?}");
    }
}

#[tokio::test]
async fn long_poll_observes_output_without_missed_wakeup() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let started = manager
        .start(
            DELAYED_OUTPUT_COMMAND.into(),
            std::path::Path::new("."),
            None,
        )
        .await
        .unwrap();
    let polling = {
        let manager = manager.clone();
        let id = started.process_id.clone();
        tokio::spawn(async move {
            // A hang guard, not a latency check: windows-latest has taken
            // over 5 s to start PowerShell on a freshly booted test shard.
            manager
                .poll(&id, Some(0), Duration::from_secs(30))
                .await
                .unwrap()
        })
    };
    let snapshot = polling.await.unwrap();
    assert!(
        snapshot.chunks.iter().any(|c| c.text.contains("wake")),
        "{snapshot:?}"
    );
    manager.shutdown().await;
}

#[tokio::test]
async fn enforces_live_limit_and_shutdown_is_terminal() {
    let manager = ProcessManager::new(ProcessLimits {
        max_live: 1,
        ..ProcessLimits::default()
    });
    let first = manager
        .start(LONG_RUNNING_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    assert_eq!(
        manager
            .start(LONG_RUNNING_COMMAND.into(), std::path::Path::new("."), None)
            .await
            .unwrap_err(),
        "live process limit reached"
    );
    manager.shutdown().await;
    assert_eq!(
        manager
            .poll(&first.process_id, None, Duration::ZERO)
            .await
            .unwrap()
            .state,
        State::Terminated
    );
}

#[tokio::test]
async fn timeout_and_stop_reach_distinct_terminal_states() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let timeout = manager
        .start(
            LONG_RUNNING_COMMAND.into(),
            std::path::Path::new("."),
            Some(Duration::from_millis(20)),
        )
        .await
        .unwrap();
    assert_eq!(
        eventually(&manager, &timeout.process_id).await.state,
        State::TimedOut
    );
    let stopped = manager
        .start(LONG_RUNNING_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    manager
        .stop(&stopped.process_id, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(
        eventually(&manager, &stopped.process_id).await.state,
        State::Terminated
    );
}

#[tokio::test]
async fn drains_all_output_before_marking_terminal() {
    let manager = ProcessManager::new(ProcessLimits {
        max_bytes: 2_000_000,
        ..ProcessLimits::default()
    });
    let started = manager
        .start(LARGE_OUTPUT_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    eventually(&manager, &started.process_id).await;
    let snapshot = manager
        .poll(&started.process_id, Some(0), Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(
        snapshot
            .chunks
            .iter()
            .map(|chunk| chunk.text.len())
            .sum::<usize>(),
        1_000_000
    );
}

#[tokio::test]
async fn retained_record_limit_removes_oldest_completed_records() {
    let manager = ProcessManager::new(ProcessLimits {
        max_records: 2,
        ..ProcessLimits::default()
    });
    let mut ids = Vec::new();
    for command in [SUCCESS_COMMAND, SUCCESS_COMMAND, SUCCESS_COMMAND] {
        let started = manager
            .start(command.into(), std::path::Path::new("."), None)
            .await
            .unwrap();
        eventually(&manager, &started.process_id).await;
        ids.push(started.process_id);
    }
    let fourth = manager
        .start(SUCCESS_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    eventually(&manager, &fourth.process_id).await;
    assert!(manager.poll(&ids[0], None, Duration::ZERO).await.is_err());
}

#[tokio::test]
async fn concurrent_poll_and_stop_do_not_deadlock() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let started = manager
        .start(LONG_RUNNING_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    let id = started.process_id;
    let operations = (0..20)
        .map(|_| {
            let manager = manager.clone();
            let id = id.clone();
            tokio::spawn(async move {
                let _ = manager.poll(&id, None, Duration::from_millis(5)).await;
            })
        })
        .collect::<Vec<_>>();
    manager.stop(&id, Duration::ZERO).await.unwrap();
    tokio::time::timeout(PROCESS_TRIPWIRE, futures_util::future::join_all(operations))
        .await
        .expect("poll and stop deadlocked past the tripwire");
    eventually(&manager, &id).await;
}

#[cfg(unix)]
async fn descendant_case(action: &str) {
    let directory = tempfile::tempdir().unwrap();
    let pid_file = directory.path().join("pid");
    let command = format!("sleep 300 & echo $! > {}; wait", pid_file.display());
    let manager = ProcessManager::new(ProcessLimits::default());
    let started = manager
        .start(
            command,
            std::path::Path::new("."),
            // Far past any real start; the timeout case pauses the clock to
            // fire it once the descendant exists.
            (action == "timeout").then_some(Duration::from_secs(60)),
        )
        .await
        .unwrap();
    let pid = tokio::time::timeout(PROCESS_TRIPWIRE, async {
        loop {
            if let Some(pid) = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|contents| contents.trim().parse::<i32>().ok())
            {
                break pid;
            }
            // timing-ok: poll interval inside the tripwire timeout
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("descendant pid was not written within the tripwire");
    match action {
        "stop" => manager
            .stop(&started.process_id, Duration::ZERO)
            .await
            .unwrap(),
        "shutdown" => manager.shutdown().await,
        "drop" => drop(manager),
        "timeout" => {
            // The paused clock jumps to the 60 s timeout once the runtime idles.
            tokio::time::pause();
            eventually(&manager, &started.process_id).await;
            tokio::time::resume();
        }
        _ => unreachable!(),
    }
    tokio::time::timeout(PROCESS_TRIPWIRE, async {
        while process_is_running(pid) {
            // timing-ok: poll interval inside the tripwire timeout
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("descendant {pid} survived {action}"));
}

// Covers: stop, timeout, async shutdown, and dropping the manager each kill
// the whole process tree, not just the shell leader
// Owner: process supervisor
#[cfg(unix)]
#[tokio::test]
async fn every_termination_path_kills_descendants() {
    for action in ["stop", "timeout", "shutdown", "drop"] {
        descendant_case(action).await;
    }
}

#[cfg(unix)]
#[test]
fn managed_process_http_server_fixture() {
    use std::io::{Read, Write};

    if std::env::var_os("RHO_PROCESS_SERVER_FIXTURE").is_none() {
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    println!(
        "RHO_PROCESS_SERVER {} {}",
        std::process::id(),
        listener.local_addr().unwrap().port()
    );
    std::io::stdout().flush().unwrap();
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        let body = "rho-coding-agent";
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_server_e2e_start_poll_access_no_duplicate_and_stop() {
    use std::net::TcpListener;
    let manager = ProcessManager::new(ProcessLimits::default());
    let executable = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .replace('\'', "'\\''");
    let command = format!(
        "RHO_PROCESS_SERVER_FIXTURE=1 '{executable}' --exact tools::process::tests::managed_process_http_server_fixture --nocapture"
    );
    let started = manager
        .start(command, std::path::Path::new("."), None)
        .await
        .unwrap();
    let (pid, port, output_cursor) = tokio::time::timeout(Duration::from_secs(15), async {
        let mut cursor = 0;
        let mut stdout = String::new();
        loop {
            let snapshot = manager
                .poll(&started.process_id, Some(cursor), Duration::from_secs(5))
                .await
                .unwrap();
            cursor = snapshot.next_cursor;
            stdout.extend(
                snapshot
                    .chunks
                    .iter()
                    .filter(|chunk| chunk.stream == Stream::Stdout)
                    .map(|chunk| chunk.text.as_str()),
            );
            let fields = stdout.split_whitespace().collect::<Vec<_>>();
            if let Some(marker) = fields
                .windows(3)
                .find(|fields| fields[0] == "RHO_PROCESS_SERVER")
            {
                let pid = marker[1].parse::<i32>().unwrap();
                let port = marker[2].parse::<u16>().unwrap();
                break (pid, port, cursor);
            }
            assert!(
                !terminal(snapshot.state),
                "server exited before reporting its address: {snapshot:?}"
            );
        }
    })
    .await
    .expect("server did not report its address");
    let url = format!("http://127.0.0.1:{port}/Cargo.toml");
    let body = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(response) = crate::reqwest_client().get(&url).send().await {
                break response.text().await.unwrap();
            }
            // timing-ok: poll interval inside the tripwire timeout
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("server did not accept connections");
    assert!(body.contains("rho-coding-agent"));
    let after_access = manager
        .poll(
            &started.process_id,
            Some(output_cursor),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
    let duplicate = manager
        .poll(
            &started.process_id,
            Some(after_access.next_cursor),
            Duration::ZERO,
        )
        .await
        .unwrap();
    assert!(duplicate.chunks.is_empty());
    manager
        .stop(&started.process_id, Duration::ZERO)
        .await
        .unwrap();
    eventually(&manager, &started.process_id).await;
    tokio::time::timeout(PROCESS_TRIPWIRE, async {
        while process_is_running(pid) || TcpListener::bind(("127.0.0.1", port)).is_err() {
            // timing-ok: poll interval inside the tripwire timeout
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("stopped server did not release its process or port");
}

#[tokio::test]
async fn concurrent_starts_atomically_enforce_live_limit() {
    let manager = ProcessManager::new(ProcessLimits {
        max_live: 1,
        ..ProcessLimits::default()
    });
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));
    let starts = (0..2)
        .map(|_| {
            let manager = manager.clone();
            let barrier = barrier.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                manager
                    .start(LONG_RUNNING_COMMAND.into(), std::path::Path::new("."), None)
                    .await
            })
        })
        .collect::<Vec<_>>();
    barrier.wait().await;
    let results = futures_util::future::join_all(starts).await;
    assert_eq!(
        results
            .iter()
            .filter(|result| result.as_ref().unwrap().is_ok())
            .count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .filter(|result| result
                .as_ref()
                .unwrap()
                .as_ref()
                .is_err_and(|error| error == "live process limit reached"))
            .count(),
        1
    );
    manager.shutdown().await;
}

#[tokio::test]
async fn invalid_utf8_retention_uses_raw_byte_cost() {
    let manager = ProcessManager::new(ProcessLimits {
        max_bytes: 2,
        max_chunks: 10,
        ..ProcessLimits::default()
    });
    let started = manager
        .start(
            "printf '\\377\\377\\377'".into(),
            std::path::Path::new("."),
            None,
        )
        .await
        .unwrap();
    eventually(&manager, &started.process_id).await;
    let snapshot = manager
        .poll(&started.process_id, Some(0), Duration::ZERO)
        .await
        .unwrap();
    assert!(snapshot.chunks.is_empty());
    assert!(snapshot.truncated);
}

/// Runs a process that prints `first`, waits until the test has read it, then
/// prints `second` and exits, so the two land in separate chunks. Returns
/// once the process finished, with the directory holding its gate file.
async fn two_chunks(
    manager: &ProcessManager,
    first: &str,
    second: &str,
) -> (tempfile::TempDir, Snapshot) {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let command =
        format!("printf '{first}'; while [ ! -e go ]; do sleep 0.01; done; printf '{second}'");
    #[cfg(windows)]
    let command = format!(
        "[Console]::Out.Write('{first}'); while (-not (Test-Path go)) {{ Start-Sleep -Milliseconds 10 }}; [Console]::Out.Write('{second}')"
    );
    let started = manager
        .start(command, directory.path(), None)
        .await
        .unwrap();
    tokio::time::timeout(PROCESS_TRIPWIRE, async {
        let mut cursor = 0;
        let mut seen = String::new();
        while seen != first {
            let snapshot = manager
                .poll(&started.process_id, Some(cursor), PROCESS_TRIPWIRE)
                .await
                .unwrap();
            assert!(!terminal(snapshot.state), "exited early: {snapshot:?}");
            cursor = snapshot.next_cursor;
            seen.extend(snapshot.chunks.iter().map(|chunk| chunk.text.as_str()));
        }
    })
    .await
    .expect("the first chunk did not arrive within the tripwire");
    std::fs::write(directory.path().join("go"), "").unwrap();
    eventually(manager, &started.process_id).await;
    (directory, started)
}

#[tokio::test]
async fn bounded_poll_advances_only_over_delivered_chunks() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let (_directory, started) = two_chunks(&manager, "first", "second").await;
    let all = manager
        .poll(&started.process_id, Some(0), Duration::ZERO)
        .await
        .unwrap();
    assert!(all.chunks.len() >= 2, "{all:?}");
    let budget = all
        .chunks
        .iter()
        .map(|chunk| {
            let mut one = all.clone();
            one.chunks = vec![chunk.clone()];
            one.next_cursor = chunk.cursor + 1;
            one.output_pending = true;
            super::output::format_snapshot(&one).len()
        })
        .max()
        .unwrap();
    let mut both = all.clone();
    both.output_pending = true;
    assert!(
        budget < super::output::format_snapshot(&both).len(),
        "one-chunk budget {budget} must not fit both chunks"
    );
    let one = manager
        .poll_bounded(&started.process_id, Some(0), Duration::ZERO, budget)
        .await
        .unwrap();
    assert_eq!(one.chunks.len(), 1);
    assert!(one.output_pending);
    assert!(one.next_cursor < one.available_cursor);
    let two = manager
        .poll_bounded(
            &started.process_id,
            Some(one.next_cursor),
            Duration::ZERO,
            budget,
        )
        .await
        .unwrap();
    assert_eq!(two.chunks.len(), 1);
    assert_ne!(one.chunks[0].text, two.chunks[0].text);
}

#[tokio::test]
async fn bounded_poll_skips_a_chunk_larger_than_the_budget() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let (_directory, started) = two_chunks(&manager, "a very large first chunk", "later").await;
    let skipped = manager
        .poll_bounded(&started.process_id, Some(0), Duration::ZERO, 2)
        .await
        .unwrap();
    assert!(skipped.chunks.is_empty());
    assert!(skipped.next_cursor > 0);
    let later = manager
        .poll_bounded(
            &started.process_id,
            Some(skipped.next_cursor),
            Duration::ZERO,
            usize::MAX,
        )
        .await
        .unwrap();
    assert!(later
        .chunks
        .iter()
        .any(|chunk| chunk.text.contains("later")));
}

#[tokio::test]
async fn aborted_stop_caller_does_not_cancel_request_or_cleanup() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let started = manager
        .start(LONG_RUNNING_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    let stop = {
        let manager = manager.clone();
        let id = started.process_id.clone();
        tokio::spawn(async move { manager.stop(&id, Duration::ZERO).await })
    };
    tokio::task::yield_now().await;
    stop.abort();
    assert_eq!(
        eventually(&manager, &started.process_id).await.state,
        State::Terminated
    );
}

async fn wait_for_exit_notification(manager: &ProcessManager) -> Vec<ProcessNotification> {
    loop {
        let notified = manager.notified_owned();
        let notifications = manager.take_notifications();
        if !notifications.is_empty() {
            return notifications;
        }
        // A hang guard, not a latency check: `exit 0` exits in 0.3-0.4 s on
        // windows-latest, but a busy runner took over 2 s to start PowerShell.
        tokio::time::timeout(Duration::from_secs(15), notified)
            .await
            .expect("process should become terminal");
    }
}

// Covers: a finished process is delivered once at the turn boundary unless poll already observed it
// Owner: process manager
#[tokio::test]
async fn finished_process_is_delivered_once_until_restored() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let started = manager
        .start(SUCCESS_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    let notifications = wait_for_exit_notification(&manager).await;
    assert_eq!(notifications.len(), 1);
    assert_eq!(notifications[0].process_id, started.process_id);
    assert_eq!(notifications[0].state, State::Exited);
    assert!(manager.take_notifications().is_empty());

    manager.restore_notifications(&notifications);
    let again = manager.take_notifications();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].process_id, started.process_id);
}

// Covers: a terminal poll counts as delivery so idle wake does not repeat it;
// the end counts as told only once the conversation is saved, since a daemon
// that dies before then leaves a conversation without the poll's answer
// Owner: process manager
#[tokio::test]
async fn terminal_poll_observes_and_suppresses_notification() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let started = manager
        .start(SUCCESS_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    let snapshot = eventually(&manager, &started.process_id).await;
    assert!(terminal(snapshot.state));
    assert!(
        manager.take_notifications().is_empty(),
        "poll of a finished process must consume the automatic delivery"
    );
    let told = || manager.kept_summaries()[0].told;
    let answered = told();
    // A cut-off turn may be saved without the answer.
    manager.notices_saved();
    let cut_off = told();
    manager.conversation_saved();
    assert_eq!((answered, cut_off, told()), (false, false, true));
}

// Covers: a process someone asked to stop is told from one its session's
// shutdown ended, so the next daemon doesn't tell the agent to start again
// what it stopped, even when the shutdown comes before the process ended
// Owner: process manager
#[tokio::test]
async fn a_stop_asked_for_is_told_from_the_shutdown() {
    for asked in [true, false] {
        let manager = ProcessManager::new(ProcessLimits::default());
        let started = manager
            .start(LONG_RUNNING_COMMAND.into(), std::path::Path::new("."), None)
            .await
            .unwrap();
        if asked {
            manager
                .stop(&started.process_id, Duration::ZERO)
                .await
                .unwrap();
        }
        manager.shutdown().await;
        let kept = &manager.kept_summaries()[0];
        assert_eq!(
            (kept.summary.state, kept.stop_asked),
            (State::Terminated, asked)
        );
    }
}

// Covers: a live background process must not pin the idle loop
// Owner: process manager
#[tokio::test]
async fn running_process_is_not_a_pending_notification() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let started = manager
        .start(LONG_RUNNING_COMMAND.into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    assert!(
        !manager.has_pending_notification(),
        "running jobs wait on Notify, not the 500ms idle tick"
    );
    manager
        .stop(&started.process_id, Duration::ZERO)
        .await
        .unwrap();
    let _ = wait_for_exit_notification(&manager).await;
    assert!(manager.take_notifications().is_empty());
}

// Covers: a shell leader that exits before its descendants must not leave the
// record running forever or finalize with an unstoppable orphan tree
// Owner: process supervisor
#[cfg(unix)]
#[tokio::test]
async fn leader_exit_terminates_surviving_descendants() {
    let manager = ProcessManager::new(ProcessLimits::default());
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("descendant.pid");
    // The background sleep inherits stdout, so without cleanup the pipe drain
    // would never reach EOF and the record would stay running.
    let command = format!("sleep 300 & echo $! > {}; exit 0", pid_file.display());
    let started = manager
        .start(command, std::path::Path::new("."), None)
        .await
        .unwrap();

    // Bounded so a regression fails fast: without tree cleanup the record
    // stays running until the descendant's own 300s sleep expires.
    let snapshot =
        tokio::time::timeout(PROCESS_TRIPWIRE, eventually(&manager, &started.process_id))
            .await
            .expect("record must reach a terminal state once the leader exits");
    assert_eq!(snapshot.state, State::Exited);
    assert_eq!(snapshot.exit_code, Some(0));

    let pid = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse::<i32>()
        .unwrap();
    // A reparented descendant can linger as an unreaped zombie whose parent is
    // a non-reaping init, so also accept a Linux Z state as gone.
    let gone = tokio::time::timeout(PROCESS_TRIPWIRE, async {
        loop {
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            #[cfg(target_os = "linux")]
            let alive = alive
                && std::fs::read_to_string(format!("/proc/{pid}/stat"))
                    .ok()
                    .and_then(|stat| {
                        // Field 3 of /proc/<pid>/stat; safe here because the comm
                        // field of `sleep` contains no spaces.
                        stat.split_whitespace().nth(2).map(|state| state != "Z")
                    })
                    .unwrap_or(false);
            if !alive {
                break;
            }
            // timing-ok: poll interval inside the tripwire timeout
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    gone.await
        .unwrap_or_else(|_| panic!("descendant {pid} survived leader exit past the tripwire"));

    // Shutdown must not hang on the finalized record.
    manager.shutdown().await;
}

#[path = "host_rail_tests.rs"]
mod host_rail;

#[tokio::test]
async fn keep_warm_holds_only_while_an_offered_start_is_live() {
    use super::tools::KeepWarmOffer;
    struct Case {
        name: &'static str,
        offer: KeepWarmOffer,
        advertised: bool,
        requested: bool,
        holds: bool,
        result_line: Option<&'static str>,
    }
    let offered = |supported| {
        let route = super::CacheWarmRoute::default();
        route.set_supported(supported);
        KeepWarmOffer::Offered(route)
    };
    let cases = [
        Case {
            name: "offered and requested",
            offer: offered(true),
            advertised: true,
            requested: true,
            holds: true,
            result_line: Some("keep_warm: on"),
        },
        Case {
            name: "route cannot send a capped ping",
            offer: offered(false),
            advertised: false,
            requested: true,
            holds: false,
            result_line: Some("keep_warm: unavailable"),
        },
        Case {
            name: "offered but not requested",
            offer: offered(true),
            advertised: true,
            requested: false,
            holds: false,
            result_line: None,
        },
        Case {
            name: "hidden ignores a stray flag",
            offer: KeepWarmOffer::Hidden,
            advertised: false,
            requested: true,
            holds: false,
            result_line: None,
        },
    ];
    for case in cases {
        let manager = ProcessManager::new(ProcessLimits::default());
        let tool = Process::new(manager.clone()).with_keep_warm(case.offer);
        assert_eq!(
            tool.spec().input_schema["properties"]
                .get("keep_warm")
                .is_some(),
            case.advertised,
            "{}: schema",
            case.name
        );
        let started = tool
            .call(
                json!({
                    "action": "start",
                    "command": LONG_RUNNING_COMMAND,
                    "keep_warm": case.requested,
                }),
                tool_context(),
                "start-call".into(),
            )
            .await
            .unwrap();
        // The model reads this line to decide whether idling is cheap.
        let result_line = started
            .content
            .lines()
            .find(|line| line.starts_with("keep_warm:"))
            .map(|line| line.split(" (").next().unwrap_or(line));
        assert_eq!(result_line, case.result_line, "{}: result", case.name);
        let process_id = header_field(&started.content, "process_id");
        assert_eq!(
            manager.has_keep_warm_hold(),
            case.holds,
            "{}: live",
            case.name
        );

        manager.stop(&process_id, Duration::ZERO).await.unwrap();
        eventually(&manager, &process_id).await;
        assert!(!manager.has_keep_warm_hold(), "{}: after stop", case.name);
    }
}

// Covers: a service never counts as a task, so it cannot hold a turn or wake
// the session, yet its exit result still waits for delivery; keep_warm on a
// service is rejected before anything spawns, even where keep_warm is offered.
// Owner: process tool arguments and manager predicates
#[tokio::test]
async fn process_kind_decides_what_counts_as_a_task() {
    use super::tools::KeepWarmOffer;
    // Some(whether the start counts as a task), or None when the arguments
    // are rejected.
    let cases: [(&str, serde_json::Value, Option<bool>); 4] = [
        (
            "kind defaults to task",
            json!({"action": "start", "command": LONG_RUNNING_COMMAND}),
            Some(true),
        ),
        (
            "task with keep_warm",
            json!({"action": "start", "command": LONG_RUNNING_COMMAND, "kind": "task", "keep_warm": true}),
            Some(true),
        ),
        (
            "service",
            json!({"action": "start", "command": LONG_RUNNING_COMMAND, "kind": "service"}),
            Some(false),
        ),
        (
            "service with keep_warm",
            json!({"action": "start", "command": LONG_RUNNING_COMMAND, "kind": "service", "keep_warm": true}),
            None,
        ),
    ];
    for (name, args, expected) in cases {
        let manager = ProcessManager::new(ProcessLimits::default());
        let route = super::CacheWarmRoute::default();
        route.set_supported(true);
        let tool = Process::new(manager.clone()).with_keep_warm(KeepWarmOffer::Offered(route));
        match (
            tool.call(args, tool_context(), "start".into()).await,
            expected,
        ) {
            (Err(_), None) => {
                assert!(manager.live_summaries().is_empty(), "{name}: spawned");
            }
            (Ok(started), Some(is_task)) => {
                let process_id = header_field(&started.content, "process_id");
                let live = (manager.has_live(), manager.has_live_task());
                let exited = manager.notified_owned();
                manager.stop(&process_id, Duration::ZERO).await.unwrap();
                tokio::time::timeout(PROCESS_TRIPWIRE, exited)
                    .await
                    .expect("stopped process should become terminal within the tripwire");
                let finished = (
                    manager.has_pending_notification(),
                    manager.has_task_result(),
                );
                assert_eq!(
                    (live, finished),
                    ((true, is_task), (true, is_task)),
                    "{name}: (has_live, has_live_task), (has_pending_notification, has_task_result)"
                );
            }
            (outcome, expected) => panic!(
                "{name}: got {:?}, expected {expected:?}",
                outcome.map(|output| output.content)
            ),
        }
    }
}
