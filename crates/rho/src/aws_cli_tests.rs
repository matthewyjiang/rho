use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};

use pretty_assertions::assert_eq;

use super::*;
use crate::process_tree::process_is_running;

/// A folder holding `aws`, a script with `body`.
fn installed(body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("aws");
    std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// A run for someone whose `PATH` finds the `aws` in `dir`.
fn run_in(dir: &Path) -> AwsCliRun {
    let path = format!("{}:/usr/bin:/bin", dir.display());
    AwsCliRun {
        arguments: ["configure", "export-credentials"]
            .map(str::to_owned)
            .into(),
        environment: Some(vec![
            ("PATH".into(), path),
            ("DIR".into(), dir.display().to_string()),
            ("HELPER_SECRET".into(), "helper".into()),
        ]),
        deadline: Duration::from_secs(60),
        lines: None,
    }
}

// Covers: `aws` is found on the PATH of whoever signs in and runs with
// their whole environment and nothing of this process's; how it ended is
// kept, and of its error output only whether the SSO session expired; one
// that prints without end is stopped.
// Owner: AWS CLI runner
#[tokio::test]
async fn the_cli_runs_as_whoever_signs_in() {
    let ended = |status, stdout: &str, stderr: &str| {
        Ok(AwsCliOutput::new(
            Some(status),
            stdout.into(),
            stderr.as_bytes(),
        ))
    };
    let cases = [
        (
            r#"cat; printf '%s|%s|%s' "$*" "$HELPER_SECRET" "$CARGO_MANIFEST_DIR""#,
            ended(0, "configure export-credentials|helper|", ""),
        ),
        ("echo hunter2 >&2; exit 255", ended(255, "", "")),
        (
            "echo 'The SSO session has expired' >&2; exit 255",
            ended(255, "", "SSO session has expired"),
        ),
        (
            "while :; do printf 0123456789abcdef; done",
            Err(AwsCliError::TooLong(OUTPUT_MAX_BYTES)),
        ),
    ];
    for (body, expected) in cases {
        let dir = installed(body);
        assert_eq!(run_once(run_in(dir.path())).await, expected, "{body}");
    }
    let empty = tempfile::tempdir().unwrap();
    let mut missing = run_in(empty.path());
    missing.environment = Some(vec![("PATH".into(), empty.path().display().to_string())]);
    assert_eq!(run_once(missing).await, Err(AwsCliError::NotFound));
}

/// Waits until the process whose id is in `file` is gone.
async fn assert_killed(file: &Path) {
    let pid: i32 = std::fs::read_to_string(file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let gone = async {
        while process_is_running(pid) {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), gone)
        .await
        .expect("a process the CLI started outlived it");
}

// Covers: a line reaches the login while the CLI still runs, and what the
// CLI started is killed with it, both when the login stops waiting and at
// the deadline.
// Owner: AWS CLI runner
#[tokio::test]
async fn an_unwaited_or_late_cli_is_killed_with_what_it_started() {
    let body = r#"sleep 300 & echo $! > "$DIR/sleeper"; echo ready; wait"#;

    let dir = installed(body);
    let (sender, mut lines) = mpsc::unbounded_channel();
    let mut run = Box::pin(run_once(AwsCliRun {
        lines: Some(sender),
        ..run_in(dir.path())
    }));
    tokio::select! {
        ended = &mut run => panic!("{ended:?}"),
        line = lines.recv() => assert_eq!(line.as_deref(), Some("ready")),
    }
    drop(run);
    assert_killed(&dir.path().join("sleeper")).await;

    let dir = installed(body);
    let deadline = Duration::from_secs(1);
    let late = run_once(AwsCliRun {
        deadline,
        ..run_in(dir.path())
    });
    assert_eq!(late.await, Err(AwsCliError::TimedOut(deadline)));
    assert_killed(&dir.path().join("sleeper")).await;
}

// Covers: a line split between two reads arrives whole, and one with no
// newline arrives when the output ends.
// Owner: AWS CLI runner
#[test]
fn lines_are_sent_whole() {
    let (sender, mut received) = mpsc::unbounded_channel();
    let mut lines = Lines::new(sender);
    for piece in ["https://a", ".example/\n\nCO", "DE"] {
        lines.feed(piece.as_bytes());
    }
    drop(lines);
    let sent: Vec<String> = std::iter::from_fn(|| received.try_recv().ok()).collect();
    assert_eq!(sent, ["https://a.example/", "", "CODE"]);
}

// Covers: stopping all runs ends one whose caller still waits, returns only
// once what it started is killed, and lets no new one start.
// Owner: AWS CLI runner
#[tokio::test]
async fn stopping_all_runs_leaves_nothing_behind() {
    let body = r#"sleep 300 & echo $! > "$DIR/sleeper"; echo ready; wait"#;
    let dir = installed(body);
    let runs = Runs::default();
    let (sender, mut lines) = mpsc::unbounded_channel();
    let run = AwsCliRun {
        lines: Some(sender),
        ..run_in(dir.path())
    };
    let stop = async {
        assert_eq!(lines.recv().await.as_deref(), Some("ready"));
        runs.stop().await;
        runs.0.borrow().under_way
    };
    let (ended, left) = tokio::join!(run_among(run, &runs), stop);
    let refused = Err(AwsCliError::NotRun("rho is restarting".into()));
    assert_eq!((ended, left), (refused.clone(), 0));
    assert_killed(&dir.path().join("sleeper")).await;
    assert_eq!(run_among(run_in(dir.path()), &runs).await, refused);
}
