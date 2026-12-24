use std::time::Duration;

use pretty_assertions::assert_eq;
use tokio::io::AsyncWriteExt;

use super::*;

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
        b"started",
        b"noise",
        Duration::from_secs(3),
        /*max_output_bytes*/ 12_000,
    );
    let message = err.to_string();
    assert!(message.contains("timed out after 3s"));
    assert!(message.contains("started"));
    assert!(message.contains("noise"));
}

#[cfg(unix)]
#[test]
fn finished_result_respects_output_budget() {
    use std::os::unix::process::ExitStatusExt;

    let status = std::process::ExitStatus::from_raw(0);
    let result = finished_result(
        status,
        &[b'y'; 200],
        b"",
        Duration::from_secs(0),
        /*max_output_bytes*/ 40,
    );
    assert!(result.contains("[truncated]"));
}

#[cfg(unix)]
#[test]
fn finished_result_uses_signal_when_exit_code_is_absent() {
    use std::os::unix::process::ExitStatusExt;

    // Wait status for termination by signal 9 (SIGKILL).
    let status = std::process::ExitStatus::from_raw(9);
    let result = finished_result(
        status,
        b"out",
        b"err",
        Duration::from_secs(0),
        /*max_output_bytes*/ 12_000,
    );
    assert!(result.contains("exit code: signal"));
}

// Covers: retained stream bytes must stop at the configured budget, and any
// dropped byte sets `truncated` (scripts read it as structured content). Each
// stream's dropped end is kept, bounded, for the hook process result.
// Owner: pure unit (shell process)
#[test]
fn stream_session_caps_retained_stdout_and_stderr() {
    let (_tx, chunk_rx) = tokio::sync::mpsc::channel(4);
    let mut streams = StreamSession {
        chunk_rx,
        readers: Vec::new(),
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdout_tail: StreamTail::new(4),
        stderr_tail: StreamTail::new(4),
        retained_bytes: 0,
        max_output_bytes: 10,
        truncated: false,
        output_open: true,
        dirty: false,
    };

    streams.apply_chunk(Some((StreamKind::Stdout, b"hello".to_vec())));
    assert!(!streams.truncated, "within budget");
    assert!(streams.dirty);
    streams.dirty = false;
    streams.apply_chunk(Some((StreamKind::Stdout, b"-world".to_vec())));
    assert!(streams.truncated, "dropped byte is reported");
    assert!(streams.dirty);
    streams.dirty = false;
    streams.apply_chunk(Some((StreamKind::Stderr, b"more".to_vec())));
    // Budget is already full, so no new bytes were retained and dirty stays false.
    assert!(!streams.dirty);
    streams.apply_chunk(Some((StreamKind::Stdout, b"extra".to_vec())));
    assert!(!streams.dirty);

    assert_eq!(streams.stdout, b"hello-worl");
    assert!(streams.stderr.is_empty());
    assert_eq!(streams.retained_bytes, 10);
    assert_eq!(
        streams.stdout.len() + streams.stderr.len(),
        streams.max_output_bytes
    );
    // stdout dropped "d" then "extra": only the last four bytes survive.
    assert_eq!(
        (
            (streams.stdout_tail.bytes(), streams.stdout_tail.lost()),
            (streams.stderr_tail.bytes(), streams.stderr_tail.lost()),
        ),
        ((&b"xtra"[..], true), (&b"more"[..], false))
    );
}

// Covers: dropped consumers must stop the reader instead of blocking writers
// Owner: pure unit (shell process)
#[tokio::test]
async fn read_stream_stops_when_consumer_disconnects() {
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    drop(rx);

    let (mut writer, reader) = tokio::io::duplex(1024);
    let reader_task = tokio::spawn(read_stream(StreamKind::Stdout, reader, tx));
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
        b"hello",
        b"",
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
