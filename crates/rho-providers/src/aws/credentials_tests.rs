use std::time::UNIX_EPOCH;

use pretty_assertions::assert_eq;

use super::*;

fn message(error: ModelError) -> String {
    match error {
        ModelError::SignIn(message) => message,
        other => panic!("{other}"),
    }
}

#[test]
fn reads_version_one_process_output() {
    let cases = [
        (
            r#"{"Version":1,"AccessKeyId":"AKID","SecretAccessKey":"s","SessionToken":"t","Expiration":"2030-01-01T00:00:00Z"}"#,
            Ok(AwsCredentials::new(
                "AKID",
                "s",
                Some("t".into()),
                Some(UNIX_EPOCH + Duration::from_secs(1_893_456_000)),
            )),
        ),
        (
            r#"{"Version":1,"AccessKeyId":"AKID","SecretAccessKey":"s"}"#,
            Ok(AwsCredentials::new("AKID", "s", None, None)),
        ),
        (
            r#"{"Version":2,"AccessKeyId":"AKID","SecretAccessKey":"s"}"#,
            Err("the AWS CLI printed credentials version 2; only version 1 is supported"),
        ),
        (
            r#"{"Version":1,"AccessKeyId":"AKID","SecretAccessKey":"s","Expiration":"soon"}"#,
            Err("the AWS CLI printed an unreadable Expiration"),
        ),
        (
            "not json",
            Err("the AWS CLI did not print version 1 credentials JSON"),
        ),
    ];
    for (stdout, expected) in cases {
        let parsed = parse_process_output(stdout.as_bytes()).map_err(message);
        assert_eq!(parsed, expected.map_err(String::from), "{stdout}");
    }
}

#[test]
fn exports_the_configured_profile_or_leaves_the_choice_to_the_cli() {
    assert_eq!(
        [export_arguments(None), export_arguments(Some("work"))],
        [
            vec!["configure", "export-credentials", "--format", "process"],
            vec![
                "configure",
                "export-credentials",
                "--format",
                "process",
                "--profile",
                "work"
            ],
        ]
    );
}

#[tokio::test]
async fn explains_a_missing_or_failing_cli() {
    let missing = AwsCliCredentials::with_program(None, "rho-test-no-such-aws-cli")
        .credentials()
        .await
        .map_err(message);
    let cases = [
        (
            missing.map(drop),
            Err("the AWS CLI (`aws`) was not found on PATH; install AWS CLI v2 to sign Bedrock requests".to_owned()),
        ),
        (
            Err(message(export_failure(
                Some("work"),
                b"\nThe SSO session associated with this profile has expired.\n",
            ))),
            Err("`aws configure export-credentials --profile work` failed: The SSO session associated with this profile has expired. Run /login aws-bedrock to sign in again".to_owned()),
        ),
        (
            Err(message(export_failure(None, b""))),
            Err("`aws configure export-credentials` failed. Run /login aws-bedrock to sign in again".to_owned()),
        ),
    ];
    for (index, (actual, expected)) in cases.into_iter().enumerate() {
        assert_eq!(actual, expected, "case {index}");
    }
}

// Covers: cached credentials are reused until near expiry or until Bedrock
// refused them, and then exported again.
// Owner: AWS credentials
#[tokio::test]
async fn exports_again_only_near_expiry_or_after_a_refusal() {
    let now = SystemTime::now();
    let lasting =
        |id: &str| AwsCredentials::new(id, "s", None, Some(now + Duration::from_secs(3600)));
    let expiring =
        |id: &str| AwsCredentials::new(id, "s", None, Some(now + Duration::from_secs(60)));
    let never = |id: &str| AwsCredentials::new(id, "s", None, None);
    // Each case: what the CLI hands out, then the key id of two reads, and
    // of a read after the first ones were refused and forgotten.
    let cases = [
        (
            "lasting credentials are reused until refused",
            vec![lasting("A"), lasting("B")],
            ["A", "A", "B"],
        ),
        (
            "credentials near expiry are exported again",
            vec![expiring("A"), lasting("B"), lasting("C")],
            ["A", "B", "C"],
        ),
        (
            "credentials without an expiry are reused until refused",
            vec![never("A"), never("B")],
            ["A", "A", "B"],
        ),
    ];
    for (name, exported, expected) in cases {
        let source = AwsCliCredentials::canned(exported);
        let first = source.credentials().await.unwrap();
        let second = source.credentials().await.unwrap();
        source.forget().await;
        let after = source.credentials().await.unwrap();
        assert_eq!(
            [&first, &second, &after].map(AwsCredentials::access_key_id),
            expected,
            "{name}"
        );
    }
}

/// A stand-in CLI that starts a child which outlives it, and records the
/// child's pid in `dir/child`, then hangs.
#[cfg(unix)]
fn hanging_cli(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("aws");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nsleep 300 &\necho $! > '{}'\nsleep 300\n",
            dir.join("child").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[cfg(unix)]
fn running(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Waits until `done` holds, yielding between looks; fails the test after
/// a tripwire deadline.
#[cfg(unix)]
async fn until(done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !done() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the condition holds before the tripwire deadline");
}

// Covers: a timeout and a dropped run (a cancel, a client that left) stop
// the CLI's whole process tree, not only the CLI.
// Owner: AWS credentials
#[cfg(unix)]
#[tokio::test]
async fn a_timeout_or_a_cancel_stops_what_the_cli_started() {
    for cancel in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let program = hanging_cli(dir.path());
        let env = AwsEnvironment::default();
        let run = run_cli(
            program.as_os_str(),
            &env,
            &["configure", "export-credentials"],
            Duration::from_secs(if cancel { 60 } else { 2 }),
        );
        let child_file = dir.path().join("child");
        if cancel {
            tokio::select! {
                _ = run => panic!("the stand-in hangs"),
                () = until(|| child_file.exists()) => {}
            }
        } else {
            assert_eq!(
                run.await.map_err(message).map(drop),
                Err("`aws configure export-credentials` did not finish within 2 seconds".into())
            );
        }
        let child: i32 = std::fs::read_to_string(&child_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        until(|| !running(child)).await;
    }
}
