use pretty_assertions::assert_eq;
use rho_tui_pty::{process_is_running, write_program};
use tempfile::TempDir;

use super::*;

// Same tripwire as the program runner's process tests.
const DEADLINE: Duration = Duration::from_secs(60);

fn helper(script: &str) -> (TempDir, ProcessEnvironment) {
    let dir = tempfile::tempdir().unwrap();
    write_program(&dir.path().join("true"), &format!("#!/bin/sh\n{script}\n"));
    let environment = ProcessEnvironment::Explicit {
        variables: [("PATH".to_owned(), ".".to_owned())].into_iter().collect(),
    };
    (dir, environment)
}

// Covers: a daemon executable shadows the session helper, shell metacharacters
// are evaluated, or stderr and inherited variables leak into the result.
// Owner: extension helper process boundary.
#[tokio::test]
async fn runs_literal_arguments_on_the_session_path() {
    let (dir, environment) = helper(
        r#"read -r ignored && exit 1
        echo diagnostic >&2
        printf '%s:%s:%s' "$PATH" "${CARGO_PKG_NAME-unset}" "$1"
        exit 7"#,
    );
    let argument = "a b; $(echo expanded)";
    let token = CancellationToken::new();
    let run_helper = |environment| {
        run(
            vec!["true".into(), argument.into()],
            dir.path(),
            environment,
            DEADLINE,
            &token,
        )
    };
    let output = run_helper(&environment).await.unwrap();
    assert_eq!(output, (7, format!(".:unset:{argument}")));
    assert!(run_helper(&ProcessEnvironment::Empty).await.is_err());
}

// Covers: returning a truncated result as if the helper had printed it.
// Owner: extension helper output contract.
#[tokio::test]
async fn accepts_the_last_byte_but_rejects_one_more() {
    let (dir, environment) = helper(r#"printf '%*s' "$1" ''"#);
    for size in [DEFAULT_MAX_OUTPUT_BYTES, DEFAULT_MAX_OUTPUT_BYTES + 1] {
        let output = run(
            vec!["true".into(), size.to_string()],
            dir.path(),
            &environment,
            DEADLINE,
            &CancellationToken::new(),
        )
        .await;
        if size == DEFAULT_MAX_OUTPUT_BYTES {
            assert_eq!(output.unwrap(), (0, " ".repeat(size)));
        } else {
            assert!(output.is_err());
        }
    }
}

// Covers: an interrupted helper leaves its background work running.
// Owner: extension helper process supervision.
#[tokio::test]
async fn cancellation_and_timeout_stop_descendants() {
    for cancel in [true, false] {
        let (dir, environment) = helper("/bin/sleep 300 & echo $! > pid; wait");
        let token = CancellationToken::new();
        let running = run(
            vec!["true".into()],
            dir.path(),
            &environment,
            DEADLINE,
            &token,
        );
        tokio::pin!(running);
        let marker = dir.path().join("pid");
        let started = async {
            loop {
                if let Some(pid) = std::fs::read_to_string(&marker)
                    .ok()
                    .and_then(|text| text.trim().parse::<i32>().ok())
                {
                    break pid;
                }
                tokio::task::yield_now().await;
            }
        };
        let pid = tokio::select! {
            pid = started => pid,
            result = &mut running => panic!("helper ended before starting descendant: {result:?}"),
        };
        tokio::time::pause();
        if cancel {
            token.cancel();
        }
        let before = tokio::time::Instant::now();
        assert!(running.await.is_err());
        assert_eq!(before.elapsed().is_zero(), cancel);
        tokio::time::resume();
        tokio::time::timeout(DEADLINE, async {
            while process_is_running(pid) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("helper descendant survived interruption");
    }
}
