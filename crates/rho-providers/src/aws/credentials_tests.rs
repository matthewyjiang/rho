use std::{sync::Mutex, time::UNIX_EPOCH};

use pretty_assertions::assert_eq;

use super::*;
use crate::auth::aws_cli::{AwsCliError, AwsCliOutput, ScriptedCli};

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
        let parsed = parse_process_output(stdout.as_bytes());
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

// Covers: a turn whose export fails says why and to sign in again, in words
// any client can show, without what the CLI printed, such as a token a `credential_process` put in its
// error.
// Owner: AWS credentials
#[tokio::test]
async fn a_failed_export_says_to_sign_in_again_without_the_clis_words() {
    let refused = AwsCliOutput::new(Some(255), Vec::new(), b"token hunter2 was refused");
    let expired = AwsCliOutput::new(
        Some(255),
        Vec::new(),
        b"Error when retrieving token from sso: Token has expired and refresh failed",
    );
    for (answer, expected) in [
        (
            Ok(refused),
            "`aws configure export-credentials --profile work` exited with status 255. Sign in to AWS Bedrock again",
        ),
        (
            Ok(expired),
            "the AWS login of profile `work` expired. Sign in to AWS Bedrock again",
        ),
        (
            Err(AwsCliError::NotFound),
            "the AWS CLI (`aws`) was not found on PATH; install AWS CLI v2 to sign Bedrock requests",
        ),
    ] {
        let cli = Arc::new(ScriptedCli(move |_: &AwsCliRun| answer.clone()));
        let source = AwsCliCredentials::new(cli, AwsEnvironment::default(), Some("work".into()));
        match source.credentials().await {
            Err(ModelError::SignIn(message)) => assert_eq!(message, expected),
            other => panic!("{other:?}"),
        }
    }
}

/// What the CLI answers when it exports key `id`.
fn exported(id: &str, expiration: Option<String>) -> AwsCliOutput {
    let printed = serde_json::json!({
        "Version": 1, "AccessKeyId": id, "SecretAccessKey": "s", "Expiration": expiration,
    });
    AwsCliOutput::new(Some(0), printed.to_string().into_bytes(), b"")
}

// Covers: cached credentials are reused until near expiry or until Bedrock
// refused them, and then exported again.
// Owner: AWS credentials
#[tokio::test]
async fn exports_again_only_near_expiry_or_after_a_refusal() {
    let now = SystemTime::now();
    let expiring_in = |id: &str, seconds| {
        let at: chrono::DateTime<chrono::Utc> = (now + Duration::from_secs(seconds)).into();
        exported(id, Some(at.to_rfc3339()))
    };
    let lasting = |id: &str| expiring_in(id, 3600);
    let expiring = |id: &str| expiring_in(id, 60);
    let never = |id: &str| exported(id, None);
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
        let answers = Mutex::new(exported.into_iter());
        let cli = ScriptedCli(move |_: &AwsCliRun| Ok(answers.lock().unwrap().next().unwrap()));
        let source = AwsCliCredentials::new(Arc::new(cli), AwsEnvironment::default(), None);
        let first = source.credentials().await.unwrap();
        let second = source.credentials().await.unwrap();
        source.forget();
        let after = source.credentials().await.unwrap();
        assert_eq!(
            [&first, &second, &after].map(|credentials| credentials.access_key_id()),
            expected,
            "{name}"
        );
    }
}

// Covers: an export nobody waits for any more, as after a cancelled turn or
// a daemon that stops, ends with its last waiter.
// Owner: AWS credentials
#[tokio::test]
async fn an_unwaited_export_is_stopped() {
    /// Never answers, and drops what `0` holds once its run is dropped.
    struct Hangs(Mutex<Option<tokio::sync::oneshot::Sender<()>>>);
    impl AwsCli for Hangs {
        fn run(
            &self,
            _: AwsCliRun,
        ) -> futures_util::future::BoxFuture<'static, Result<AwsCliOutput, AwsCliError>> {
            let running = self.0.lock().unwrap().take();
            async move {
                let _running = running;
                std::future::pending().await
            }
            .boxed()
        }
    }
    let (running, mut stopped) = tokio::sync::oneshot::channel();
    let cli = Arc::new(Hangs(Mutex::new(Some(running))));
    let source = AwsCliCredentials::new(cli, AwsEnvironment::default(), None);
    let mut waiting = Box::pin(source.credentials());
    assert!(futures_util::poll!(&mut waiting).is_pending());
    assert!(stopped.try_recv() == Err(tokio::sync::oneshot::error::TryRecvError::Empty));
    drop(waiting);
    assert!(stopped.try_recv() == Err(tokio::sync::oneshot::error::TryRecvError::Closed));
}
