use super::*;
use pretty_assertions::assert_eq;

// Covers: cancellation and timeout must close an inline shell descendant's connection.
// Owner: OS process lifecycle. A PTY cannot observe descendant ownership directly.
#[cfg(unix)]
#[tokio::test]
async fn cleanup_terminates_inline_shell_descendants() {
    use tokio::io::AsyncReadExt;
    enum Cleanup {
        Cancellation,
        Timeout,
    }
    for cleanup in [Cleanup::Cancellation, Cleanup::Timeout] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        // The shell waits while its child holds a socket. Accept is the readiness
        // signal; the existing inline-shell deadline is only a failure bound.
        let script =
            format!("import socket; s=socket.create_connection((\"127.0.0.1\",{port})); s.recv(1)");
        let command = format!("python3 -c '{script}' & wait");
        let task = tokio::spawn(async move { execute("sh", &command, Path::new(".")).await });
        let (mut connection, _) = tokio::time::timeout(INLINE_SHELL_TIMEOUT, listener.accept())
            .await
            .expect("descendant did not connect")
            .unwrap();
        match cleanup {
            Cleanup::Cancellation => {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            }
            Cleanup::Timeout => {
                // Only advance after the socket proves the descendant is running.
                tokio::time::pause();
                tokio::time::advance(INLINE_SHELL_TIMEOUT).await;
                let result = task.await.unwrap();
                tokio::time::resume();
                assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
            }
        }
        let mut byte = [0];
        let closed = tokio::time::timeout(INLINE_SHELL_TIMEOUT, connection.read(&mut byte)).await;
        // On failure, dropping the socket also releases the fixture's recv call.
        drop(connection);
        assert_eq!(closed.expect("descendant survived cleanup").unwrap(), 0);
    }
}

#[test]
fn parses_context_and_local_prefixes_distinctly() {
    assert_eq!(
        InlineShellMode::parse("! echo hello"),
        Some((InlineShellMode::IncludeInContext, "echo hello"))
    );
    assert_eq!(
        InlineShellMode::parse("!! echo hello"),
        Some((InlineShellMode::ExcludeFromContext, "echo hello"))
    );
    assert_eq!(InlineShellMode::parse("hello"), None);
}

/// A stream short enough to be kept whole.
fn short_stream(text: &str) -> CapturedStream {
    CapturedStream::new(text.as_bytes(), &StreamTail::new(/*limit*/ 1))
}

#[test]
fn formats_context_with_command_and_both_streams() {
    let output = ShellOutput {
        shell: "bash".into(),
        command: "echo hello".into(),
        stdout: short_stream("hello\n"),
        stderr: short_stream("warning\n"),
        exit_code: "0".into(),
        ok: true,
    };

    let context = context_text(&output, /*max*/ 512);
    assert!(context.contains("echo hello"));
    assert!(context.contains("hello\n"));
    assert!(context.contains("warning\n"));
    assert!(context.contains("exit code: 0"));

    // A limit with no room for the output still says what ran and how it ended.
    let context = context_text(&output, /*max*/ 1);
    assert!(context.contains("echo hello"));
    assert!(context.contains("exit code: 0"));
}

// Covers: a long stdout must not push stderr, either stream's last line or the
// exit code out of what the model gets.
// Owner: inline shell capture through context formatting. The card shows
// another part of the output, so a PTY can't see this.
#[cfg(unix)]
#[tokio::test]
async fn long_output_keeps_both_stream_ends_and_the_exit_code_in_context() {
    let limit = 512;
    let command = "for fd in 1 2; do printf 'start%s' $fd >&$fd; i=0; while [ $i -lt 300 ]; do printf '界🦀' >&$fd; i=$((i+1)); done; printf 'error%s' $fd >&$fd; done; exit 23";
    let output = execute_streaming("sh", command, Path::new("."), /*updates*/ None, limit)
        .await
        .unwrap();
    let text = context_text(&output, limit);
    assert!(text.ends_with("exit code: 23"), "{text}");
    assert!(text.len() <= limit, "{} bytes", text.len());
    assert!(!text.contains('�'), "{text}");
    for part in [command, "start1", "error1", "start2", "error2"] {
        assert!(text.contains(part), "missing {part}: {text}");
    }
}

// Covers: the parent-PATH wrapper must only reach shells that parse POSIX
// parameter expansion; fish (in the picker) would fail to parse it
// Owner: pure unit (inline shell)
#[test]
fn login_path_wrapper_targets_posix_login_shells_only() {
    let wrapped = rho_tools::login_shell_script("true");
    let cases = [
        ("bash", vec!["-lc", wrapped.as_str()], true),
        ("/usr/bin/zsh", vec!["-lc", wrapped.as_str()], true),
        ("ZSH.exe", vec!["-lc", wrapped.as_str()], true),
        ("ash", vec!["-lc", "true"], false),
        ("mksh", vec!["-lc", "true"], false),
        ("busybox", vec!["-lc", "true"], false),
        ("elvish", vec!["-lc", "true"], false),
        ("custom-shell.exe", vec!["-lc", "true"], false),
        ("fish", vec!["-lc", "true"], false),
        ("sh", vec!["-c", "true"], false),
        ("sh.exe", vec!["-c", "true"], false),
        ("cmd.exe", vec!["/C", "true"], false),
        (
            "pwsh",
            vec!["-NoLogo", "-NoProfile", "-Command", "true"],
            false,
        ),
    ];
    for (shell, args, carries_parent_path) in cases {
        assert_eq!(
            ShellArgv::for_shell(shell, "true"),
            ShellArgv {
                args: args.into_iter().map(str::to_string).collect(),
                carries_parent_path,
            },
            "{shell}"
        );
    }
}

#[tokio::test]
async fn executes_with_selected_shell() {
    if cfg!(windows) {
        return;
    }
    let output = execute("sh", "printf inline-shell", Path::new("."))
        .await
        .unwrap();

    assert!(output.ok);
    assert_eq!(output.stdout.card, "inline-shell");
}

// The command blocks on a FIFO until the test has seen the first chunk, so
// streaming is proven without a wall-clock sleep.
#[cfg(unix)]
#[tokio::test]
async fn streams_output_before_command_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("release");
    let fifo_c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
    let command = format!(
        "printf streamed; read _ < '{}'; printf finished",
        fifo.display()
    );
    let (updates_tx, mut updates_rx) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        execute_streaming(
            "sh",
            &command,
            Path::new("."),
            Some(updates_tx),
            rho_sessions::config::DEFAULT_MAX_OUTPUT_BYTES,
        )
        .await
    });

    let update = tokio::time::timeout(INLINE_SHELL_TIMEOUT, updates_rx.recv())
        .await
        .expect("first output should stream before the command finishes")
        .expect("stream should remain connected");
    assert_eq!(update.text, "streamed");
    assert!(!task.is_finished());

    tokio::task::spawn_blocking(move || std::fs::write(fifo, "\n"))
        .await
        .unwrap()
        .unwrap();
    let output = task.await.unwrap().unwrap();
    assert_eq!(output.stdout.card, "streamedfinished");
}

// Covers: a character split across two pipe reads must not stream as U+FFFD.
// Owner: pure unit (UTF-8 chunk boundary math)
#[test]
fn incomplete_utf8_suffix_len_holds_back_only_unfinished_sequences() {
    let cases: [(&[u8], usize); 8] = [
        (b"", 0),
        (b"abc", 0),
        // Complete two, three and four byte sequences hold back nothing.
        ("é".as_bytes(), 0),
        ("界".as_bytes(), 0),
        ("🦀".as_bytes(), 0),
        // Truncated sequences hold back exactly the bytes seen so far.
        (&"é".as_bytes()[..1], 1),
        (&"界".as_bytes()[..2], 2),
        (&"🦀".as_bytes()[..3], 3),
    ];

    for (bytes, expected) in cases {
        assert_eq!(incomplete_utf8_suffix_len(bytes), expected, "{bytes:?}");
    }
}

/// Yields one preset chunk per read so pipe boundaries are exact.
struct ChunkedReader {
    chunks: std::collections::VecDeque<Vec<u8>>,
}

impl tokio::io::AsyncRead for ChunkedReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if let Some(chunk) = self.chunks.pop_front() {
            buffer.put_slice(&chunk);
        }
        std::task::Poll::Ready(Ok(()))
    }
}

async fn collect_stream(chunks: &[&[u8]], max_output_bytes: usize) -> (String, Vec<String>) {
    let (updates_tx, mut updates_rx) = tokio::sync::mpsc::unbounded_channel();
    let reader = ChunkedReader {
        chunks: chunks.iter().map(|chunk| chunk.to_vec()).collect(),
    };
    let output = read_stream(
        reader,
        ShellStreamKind::Stdout,
        Some(updates_tx),
        tokio::time::Instant::now() + std::time::Duration::from_secs(30),
        max_output_bytes,
    )
    .await
    .expect("in-memory reader cannot fail");
    let mut streamed = Vec::new();
    while let Ok(update) = updates_rx.try_recv() {
        streamed.push(update.text);
    }
    (output.card, streamed)
}

// Covers: streamed shell output must be decoded on character boundaries, so the
// live card never shows replacement characters the finished card lacks.
// Owner: pure unit (stream decoding)
#[tokio::test]
async fn streams_characters_split_across_reads_without_replacement() {
    let bytes = "a界b".as_bytes();
    let (output, streamed) = collect_stream(&[&bytes[..2], &bytes[2..]], 1024).await;

    assert_eq!(output, "a界b");
    assert_eq!(streamed, vec!["a".to_string(), "界b".to_string()]);
}

// Covers: a command that never stops printing must not grow the buffer without
// bound; output stops at the configured cap and says so.
// Owner: pure unit (stream capping)
#[tokio::test]
async fn caps_streamed_output_at_the_configured_limit() {
    let (output, streamed) = collect_stream(&[b"abcd", b"efgh"], 6).await;

    assert_eq!(output, format!("abcdef{TRUNCATION_NOTICE}"));
    assert_eq!(streamed.concat(), format!("abcdef{TRUNCATION_NOTICE}"));
}

// Covers: the persisted shell display must keep the command output, not just the header.
// Owner: tui inline shell persistence
#[test]
fn display_text_preserves_command_output() {
    let output = ShellOutput {
        shell: "bash".into(),
        command: "printf hello".into(),
        stdout: short_stream("hello"),
        stderr: short_stream(""),
        exit_code: "0".into(),
        ok: true,
    };

    assert_eq!(
        display_text(&output, /*included_in_context*/ true)
            .lines()
            .last(),
        Some("hello")
    );
}

// Covers: themed shell card cache must miss after Theme::generation() bumps.
// Owner: tui inline shell render cache
#[tokio::test]
async fn shell_render_cache_misses_after_theme_generation_change() {
    crate::tui::theme::Theme::apply_committed("terminal");
    let mut task = PendingShellTask::test_task("hello");
    let first = task
        .rendered_lines(40, 8, 4)
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    crate::tui::theme::Theme::apply_committed("one-half-light");
    let generation = crate::tui::theme::Theme::generation();
    let second = task
        .rendered_lines(40, 8, 4)
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    let cached_generation = task
        .render_cache
        .as_ref()
        .map(|cache| cache.theme_generation);
    crate::tui::theme::Theme::apply_committed("terminal");
    assert_eq!(first, second);
    assert_eq!(cached_generation, Some(generation));
    task.handle.abort();
}
