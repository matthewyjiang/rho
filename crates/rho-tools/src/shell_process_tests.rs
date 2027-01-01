use std::time::Duration;

use pretty_assertions::assert_eq;
use tokio::io::AsyncWriteExt;

use super::*;
use crate::process_stream::read_stream;

// Covers: timeout_seconds 0 must fail at arg validation, not spawn-then-timeout
// Owner: pure unit (shell process)
#[test]
fn shell_args_timeout_rejects_zero() {
    let cases = [
        (None, Ok(None)),
        (Some(1_u64), Ok(Some(Duration::from_secs(1)))),
        (
            Some(0_u64),
            Err("timeout_seconds must be greater than zero"),
        ),
    ];

    for (timeout_seconds, expected) in cases {
        let args = ShellArgs {
            command: "true".into(),
            title: None,
            timeout_seconds,
        };
        let result = args.timeout().map_err(|error| error.to_string());
        assert_eq!(
            result,
            expected.map_err(str::to_owned),
            "timeout_seconds={timeout_seconds:?}"
        );
    }
}

// Covers: timeout errors must keep partial streams for diagnosis
// Owner: pure unit (shell process)
#[test]
fn timeout_error_includes_partial_output() {
    let err = timeout_error(
        &LongText::whole("started"),
        &LongText::whole("noise"),
        Duration::from_secs(3),
        /*max_output_bytes*/ 12_000,
    );
    let message = err.to_string();
    assert!(message.contains("timed out after 3s"));
    assert!(message.contains("started"));
    assert!(message.contains("noise"));
}

// Covers: over the budget, a command keeps its exit code, the end of each
// stream and a short stream whole; at the budget nothing changes.
// Owner: pure unit (shell process)
#[test]
fn long_output_keeps_both_ends_and_the_footer() {
    let render = |stdout: &str, stderr: &str, max| {
        finished_content(
            Some("3"),
            &LongText::whole(stdout),
            &LongText::whole(stderr),
            Duration::from_secs(1),
            max,
        )
    };
    let long = format!("first\n{}last", "middle\n".repeat(400));
    let whole = render(&long, "", usize::MAX);
    assert_eq!(render(&long, "", whole.len()), whole);

    for (stdout, stderr, max) in [
        (long.as_str(), "", whole.len() - 1),
        (&long, "short", 1000),
        ("short", &long, 1000),
        (&long, &long, 1000),
    ] {
        let text = render(stdout, stderr, max);
        assert!(text.len() <= max, "{} > {max}", text.len());
        let shown = parse_shell_content(&text);
        assert_eq!((shown.exit_code, shown.duration_ms), (Some(3), Some(1000)));
        for (stream, shown) in [(stdout, shown.stdout), (stderr, shown.stderr)] {
            if stream == long {
                assert!(shown.starts_with("first\n"), "{shown}");
                assert!(shown.ends_with("\nlast"), "{shown}");
            } else {
                assert_eq!(shown, stream);
            }
        }
    }
}

// Covers: a timeout whose output is over the budget keeps the timeout line and
// the last output
// Owner: pure unit (shell process)
#[test]
fn long_timeout_output_keeps_its_end() {
    let long = LongText::whole(format!("{}last", "middle\n".repeat(400)));
    let message = timeout_error(
        &long,
        &LongText::whole(""),
        Duration::from_secs(3),
        /*max_output_bytes*/ 1000,
    )
    .to_string();
    assert!(message.len() <= 1000);
    let shown = parse_shell_content(&message);
    assert_eq!(shown.notice.as_deref(), Some("command timed out after 3s"));
    assert!(shown.stdout.ends_with("\nlast"));
}

#[cfg(unix)]
#[test]
fn finished_result_uses_signal_when_exit_code_is_absent() {
    use std::os::unix::process::ExitStatusExt;

    // Wait status for termination by signal 9 (SIGKILL).
    let status = std::process::ExitStatus::from_raw(9);
    let result = finished_result(
        status,
        &LongText::whole("out"),
        &LongText::whole("err"),
        Duration::from_secs(0),
        /*max_output_bytes*/ 12_000,
    );
    assert!(result.contains("exit code: signal"));
}

/// A session whose readers the test plays, through `chunk_rx`.
fn stream_session(
    chunk_rx: tokio::sync::mpsc::Receiver<(StreamKind, Vec<u8>)>,
    max_output_bytes: usize,
) -> StreamSession {
    StreamSession {
        chunk_rx,
        readers: Vec::new(),
        last_read: RunCancellation::new(),
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdout_tail: stream_tail(max_output_bytes),
        stderr_tail: stream_tail(max_output_bytes),
        recent: None,
        retained_bytes: 0,
        max_output_bytes,
        truncated: false,
        output_open: true,
        dirty: false,
    }
}

// Covers: retained stream bytes must stop at the configured budget, except
// that a late stream keeps its start, and any
// dropped byte sets `truncated` (scripts read it as structured content). Each
// stream's dropped end is kept, bounded, for the hook process result.
// Owner: pure unit (shell process)
#[test]
fn stream_session_caps_retained_stdout_and_stderr() {
    let (_tx, chunk_rx) = tokio::sync::mpsc::channel(4);
    let mut streams = stream_session(chunk_rx, /*max_output_bytes*/ 10);
    streams.stdout_tail = StreamTail::new(4);
    streams.stderr_tail = StreamTail::new(4);

    streams.apply_chunk(Some((StreamKind::Stdout, b"hello".to_vec())));
    assert!(!streams.truncated, "within budget");
    assert!(streams.dirty);
    streams.dirty = false;
    streams.apply_chunk(Some((StreamKind::Stdout, b"-world".to_vec())));
    assert!(streams.truncated, "dropped byte is reported");
    assert!(streams.dirty);
    streams.dirty = false;
    streams.apply_chunk(Some((StreamKind::Stderr, b"more".to_vec())));
    // The budget is full, but stderr's start, a quarter of it, is still kept.
    assert!(streams.dirty);
    streams.dirty = false;
    streams.apply_chunk(Some((StreamKind::Stdout, b"extra".to_vec())));
    assert!(!streams.dirty);

    assert_eq!(streams.stdout, b"hello-worl");
    assert_eq!(streams.stderr, b"mo");
    // stdout dropped "d" then "extra": only the last four bytes survive.
    assert_eq!(
        (
            (streams.stdout_tail.bytes(), streams.stdout_tail.lost()),
            (streams.stderr_tail.bytes(), streams.stderr_tail.lost()),
        ),
        ((&b"xtra"[..], 2), (&b"re"[..], 0))
    );
}

// Covers: dropped consumers must stop the reader instead of blocking writers
// Owner: pure unit (shell process)
#[tokio::test]
async fn read_stream_stops_when_consumer_disconnects() {
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    drop(rx);

    let (mut writer, reader) = tokio::io::duplex(1024);
    let reader_task = tokio::spawn(read_stream(
        StreamKind::Stdout,
        reader,
        tx,
        RunCancellation::new(),
    ));
    // Keep the write side open so the reader only exits because send fails,
    // not because the duplex peer closed. One write is enough to surface the
    // failed channel send; abort if the writer blocks on a full duplex buffer.
    let writer_task = tokio::spawn(async move {
        let _ = writer.write_all(&[b'x'; 256]).await;
        std::future::pending::<()>().await;
    });

    tokio::time::timeout(Duration::from_secs(10), reader_task)
        .await
        .expect("read_stream should stop after the consumer disconnects")
        .expect("reader task should finish cleanly");
    writer_task.abort();
}

// Covers: what a command wrote is in its result though the runtime was too busy
// to read any of it before the grace for its output ran out.
// Owner: shell process
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn output_a_busy_runtime_has_not_read_is_not_lost() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "echo out; echo err >&2"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel(4);
    let streams = stream_session(chunk_rx, /*max_output_bytes*/ 1000);
    let (stdout, stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let last_read = streams.last_read.clone();
    // The readers' first turn comes once the grace is over.
    tokio::spawn(async move {
        last_read.cancelled().await;
        tokio::join!(
            read_pipe(
                StreamKind::Stdout,
                stdout,
                chunk_tx.clone(),
                last_read.clone()
            ),
            read_pipe(StreamKind::Stderr, stderr, chunk_tx, last_read.clone()),
        )
    });
    child.wait().await.unwrap();

    let output = streams.finish().await;

    assert_eq!(
        (output.stdout, output.stderr),
        (b"out\n".to_vec(), b"err\n".to_vec())
    );
}

/// Reader that yields one chunk and then fails, standing in for a pipe that
/// breaks mid-command.
struct FailingReader {
    delivered: bool,
}

impl tokio::io::AsyncRead for FailingReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.delivered {
            return std::task::Poll::Ready(Err(std::io::Error::other("pipe exploded")));
        }
        self.delivered = true;
        buf.put_slice(b"partial");
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn stream_read_failure_is_reported_on_stderr() {
    let (chunk_tx, mut chunk_rx) = tokio::sync::mpsc::channel(4);
    read_stream(
        StreamKind::Stdout,
        FailingReader { delivered: false },
        chunk_tx,
        RunCancellation::new(),
    )
    .await;

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    while let Some((kind, bytes)) = chunk_rx.recv().await {
        match kind {
            StreamKind::Stdout => stdout.extend(bytes),
            StreamKind::Stderr => stderr.extend(bytes),
        }
    }

    assert_eq!(String::from_utf8(stdout).unwrap(), "partial");
    assert_eq!(
        String::from_utf8(stderr).unwrap(),
        "\n[rho: stdout capture ended early: pipe exploded]\n"
    );
}

// Covers: the presentation parser recovers notice, both streams, exit, and duration
// from every envelope shape, without splitting on sentinel text inside stdout
// Owner: pure unit (shell process parser)
#[test]
fn shell_content_parses_every_envelope_shape() {
    for (case, content, expected) in [
        (
            "signal exit status",
            "stdout:\nout\n\nstderr:\nerr\n\ntime: 1.5s  exit code: signal",
            ShellContent {
                stdout: "out".into(),
                stderr: "err".into(),
                exit_status: Some("signal".into()),
                duration_ms: Some(1500),
                ..ShellContent::default()
            },
        ),
        (
            "bare success output is stdout",
            "hello",
            ShellContent {
                stdout: "hello".into(),
                ..ShellContent::default()
            },
        ),
        (
            "sentinel text stays inside labeled stdout",
            "stdout:\nhello\n\nexit code: 1\n\ntime: 0.2s",
            ShellContent {
                stdout: "hello\n\nexit code: 1".into(),
                duration_ms: Some(200),
                ..ShellContent::default()
            },
        ),
        (
            "stderr alone",
            "stderr:\nboom\n\n\ntime: 0.0s  exit code: 3",
            ShellContent {
                stderr: "boom".into(),
                exit_code: Some(3),
                duration_ms: Some(0),
                ..ShellContent::default()
            },
        ),
        (
            "exit-only failure",
            "exit code: 2",
            ShellContent {
                exit_code: Some(2),
                ..ShellContent::default()
            },
        ),
        (
            "dropped data note",
            "[structured data truncated: max_output_bytes 9, received 10 bytes]\nstdout:\nout\n\nstderr:\nerr\n\ntime: 0.0s  exit code: 3",
            ShellContent {
                stdout: "out".into(),
                stderr: "err".into(),
                exit_code: Some(3),
                duration_ms: Some(0),
                ..ShellContent::default()
            },
        ),
        (
            "a command that goes on in the background",
            "stdout:\nout\n\n\nstderr:\nerr\n\nStill running after 2 minutes, now process 7f3a. You'll be told when it ends; `process` can poll or stop it.",
            ShellContent {
                stdout: "out".into(),
                stderr: "err".into(),
                duration_ms: Some(120_000),
                running: true,
                ..ShellContent::default()
            },
        ),
        (
            "one that goes on and printed nothing",
            "Still running after 1 minute, now process 7f3a. You'll be told when it ends; `process` can poll or stop it.",
            ShellContent {
                duration_ms: Some(60_000),
                running: true,
                ..ShellContent::default()
            },
        ),
        (
            "a finished command that prints the same words",
            "stdout:\nStill running after 2 minutes, now process 7f3a.\n\ntime: 0.2s",
            ShellContent {
                stdout: "Still running after 2 minutes, now process 7f3a.".into(),
                duration_ms: Some(200),
                ..ShellContent::default()
            },
        ),
        (
            "timeout notice keeps nested stderr sections",
            "command timed out after 5s\n\nstdout:\na\n\nstderr:\nb\n\nstderr:\nwarning",
            ShellContent {
                notice: Some("command timed out after 5s".into()),
                stdout: "a\n\nstderr:\nb".into(),
                stderr: "warning".into(),
                ..ShellContent::default()
            },
        ),
    ] {
        assert_eq!(parse_shell_content(content), expected, "{case}");
    }
}

// Covers: success keeps the stdout label and duration, not exit 0
// Owner: pure unit (shell process)
#[cfg(unix)]
#[test]
fn finished_success_keeps_time_and_stdout_label() {
    use std::os::unix::process::ExitStatusExt;

    let result = finished_result(
        std::process::ExitStatus::from_raw(0),
        &LongText::whole("hello"),
        &LongText::whole(""),
        Duration::from_millis(200),
        /*max_output_bytes*/ 12_000,
    );
    assert_eq!(result, "stdout:\nhello\n\ntime: 0.2s");
}

// Covers: environment policy decides whether the parent PATH is re-exported,
// and an explicit environment's own PATH is (#1659)
// Owner: pure unit (shell process)
#[test]
fn parent_path_follows_environment_policy() {
    let expected_path = std::env::var_os("PATH");
    assert!(expected_path.is_some(), "test process must have a PATH");
    let inherited = expected_path.clone();
    let cases = [
        ("empty", ProcessEnvironment::Empty, None),
        (
            "inherit_all",
            ProcessEnvironment::InheritAll,
            inherited.clone(),
        ),
        (
            "inherit_except_other",
            ProcessEnvironment::inherit_except(["HOME"]),
            inherited.clone(),
        ),
        (
            "inherit_except_path",
            ProcessEnvironment::inherit_except(["PATH"]),
            None,
        ),
        (
            "inherit_listed_with_path",
            ProcessEnvironment::InheritListed {
                variable_names: vec!["PATH".into()],
            },
            inherited.clone(),
        ),
        (
            "inherit_listed_without_path",
            ProcessEnvironment::InheritListed {
                variable_names: vec!["HOME".into()],
            },
            None,
        ),
        (
            "explicit_with_path",
            ProcessEnvironment::Explicit {
                variables: [("PATH".to_owned(), "/client/bin".to_owned())]
                    .into_iter()
                    .collect(),
            },
            Some("/client/bin".into()),
        ),
        (
            "explicit_without_path",
            ProcessEnvironment::Explicit {
                variables: [("HOME".to_owned(), "/client".to_owned())]
                    .into_iter()
                    .collect(),
            },
            None,
        ),
    ];

    for (name, environment, expected) in cases {
        assert_eq!(parent_path_for(&environment), expected, "{name}");
    }
}

// Covers: login init (/etc/profile) must not drop parent-only PATH entries (#1147)
// Owner: integration (bash login shell)
#[cfg(unix)]
#[tokio::test]
async fn login_shell_keeps_parent_path_entries() {
    const MARKER_DIR: &str = "/rho-parent-only-path";
    // Child-only override: the parent PATH is not mutated.
    let parent_path = format!("{MARKER_DIR}:{}", std::env::var("PATH").unwrap());
    // An empty HOME keeps the developer's own ~/.profile out of the run: it may
    // reorder PATH on purpose. System login init is what the fix guards.
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new("bash");
    command
        .args(["-lc", &login_shell_script("printf '%s' \"$PATH\"")])
        .env("HOME", home.path())
        .env("PATH", &parent_path)
        .env(PARENT_PATH_VAR, &parent_path)
        .stdin(Stdio::null())
        .kill_on_drop(true);

    let output = command.output().await.expect("login shell should run");
    let child_path = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "login shell should succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        child_path.split(':').next(),
        Some(MARKER_DIR),
        "parent PATH must lead after login init: {child_path}"
    );
}

// Covers: without the parent PATH variable the wrapper leaves PATH alone
// Owner: integration (bash)
#[cfg(unix)]
#[tokio::test]
async fn login_shell_script_is_inert_without_parent_path() {
    // Resolve bash before PATH is replaced in the child; the runtime looks it up there.
    let bash = which_bash();
    let output = Command::new(bash)
        .args(["-c", &login_shell_script("printf '%s' \"$PATH\"")])
        .env("PATH", "/only")
        .env_remove(PARENT_PATH_VAR)
        .stdin(Stdio::null())
        .output()
        .await
        .expect("bash should run");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "/only");
}

#[cfg(unix)]
fn which_bash() -> std::path::PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("bash"))
        .find(|candidate| candidate.is_file())
        .expect("bash on PATH")
}
