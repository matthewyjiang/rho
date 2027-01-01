use pretty_assertions::assert_eq;
use rho_tui_pty::{process_is_running, write_program};
use tempfile::TempDir;

use super::*;

// Same tripwire as the program runner's process tests.
const DEADLINE: Duration = Duration::from_secs(60);

fn helper(script: &str) -> (TempDir, ProcessEnvironment) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("work")).unwrap();
    write_program(&dir.path().join("true"), &format!("#!/bin/sh\n{script}\n"));
    let environment = ProcessEnvironment::Explicit {
        variables: [("PATH".to_owned(), dir.path().display().to_string())]
            .into_iter()
            .collect(),
    };
    (dir, environment)
}

// Covers: a daemon executable shadows the session helper, shell metacharacters
// are evaluated, or stderr and inherited variables leak into the result.
// Owner: extension helper process boundary.
#[tokio::test]
async fn runs_literal_arguments_on_the_session_path() {
    let (dir, _) = helper(
        r#"read -r ignored && exit 1
        echo diagnostic >&2
        printf '%s:%s:%s' "$PATH" "${CARGO_PKG_NAME-unset}" "$1"
        exit 7"#,
    );
    let argument = "a b; $(echo expanded)";
    let token = CancellationToken::new();
    let cwd = dir.path().join("work");
    let link = cwd.join("external");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    let environment = ProcessEnvironment::Explicit {
        variables: [("PATH".to_owned(), link.display().to_string())]
            .into_iter()
            .collect(),
    };
    let run_helper = |environment| {
        run(
            vec!["true".into(), argument.into()],
            &cwd,
            environment,
            DEADLINE,
            &token,
        )
    };
    let output = run_helper(&environment).await.unwrap();
    assert_eq!(
        output,
        (
            7,
            format!(
                "{}:unset:{argument}",
                dir.path().canonicalize().unwrap().display()
            )
        )
    );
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
            &dir.path().join("work"),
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
        let cwd = dir.path().join("work");
        let running = run(vec!["true".into()], &cwd, &environment, DEADLINE, &token);
        tokio::pin!(running);
        let marker = cwd.join("pid");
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
            assert!(matches!(
                futures_util::poll!(&mut running),
                std::task::Poll::Ready(Err(_))
            ));
        } else {
            assert!(running.await.is_err());
        }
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

// Covers: PATH entries controlled by the command's directory are consulted
// before the command is approved. Owner: helper lookup.
#[tokio::test]
async fn skips_relative_empty_and_working_directory_entries() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    std::fs::create_dir(cwd.join("bin")).unwrap();
    for path in [cwd.join("true"), cwd.join("bin/true")] {
        write_program(&path, "#!/bin/sh\nprintf unexpected\n");
    }
    let environment = ProcessEnvironment::Explicit {
        variables: [(
            "PATH".to_string(),
            format!(":.:bin:{}:/usr/bin:/bin", cwd.display()),
        )]
        .into_iter()
        .collect(),
    };
    let output = run(
        vec!["true".into()],
        &cwd,
        &environment,
        DEADLINE,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(output, (0, String::new()));
}

// Covers: a session opened at home or above it cannot find a helper installed
// in the user's own bin directory. Owner: helper PATH policy.
#[tokio::test]
async fn helpers_in_home_bin_work_from_home_and_its_parent() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().canonicalize().unwrap();
    let home = parent.join("home");
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_program(&bin.join("demo"), "#!/bin/sh\nprintf available\n");
    let environment = ProcessEnvironment::Explicit {
        variables: [
            ("HOME".to_owned(), home.display().to_string()),
            ("PATH".to_owned(), bin.display().to_string()),
        ]
        .into_iter()
        .collect(),
    };
    for cwd in [&home, &parent] {
        let output = run(
            vec!["demo".into()],
            cwd,
            &environment,
            DEADLINE,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(output, (0, "available".to_owned()));
    }
}
