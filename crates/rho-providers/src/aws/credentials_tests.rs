use std::time::UNIX_EPOCH;

use pretty_assertions::assert_eq;

use super::*;

fn message(error: ModelError) -> String {
    match error {
        ModelError::Credentials(message) => message,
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
            Err("`aws configure export-credentials --profile work` failed: The SSO session associated with this profile has expired. Sign in to the AWS profile, for example with `aws sso login --profile work`, or choose another with /login aws-bedrock".to_owned()),
        ),
        (
            Err(message(export_failure(None, b""))),
            Err("`aws configure export-credentials` failed. Sign in to the AWS profile, for example with `aws sso login`, or choose another with /login aws-bedrock".to_owned()),
        ),
    ];
    for (index, (actual, expected)) in cases.into_iter().enumerate() {
        assert_eq!(actual, expected, "case {index}");
    }
}

#[tokio::test]
async fn exports_again_only_near_expiry_or_when_credentials_are_refused() {
    let now = SystemTime::now();
    let lasting =
        |id: &str| AwsCredentials::new(id, "s", None, Some(now + Duration::from_secs(3600)));
    let expiring =
        |id: &str| AwsCredentials::new(id, "s", None, Some(now + Duration::from_secs(60)));
    let never = |id: &str| AwsCredentials::new(id, "s", None, None);
    // Each case: what the CLI hands out, then the key id of two reads, a
    // replacement of the first, and a read after it.
    let cases = [
        (
            "lasting credentials are reused until refused",
            vec![lasting("A"), lasting("B")],
            ["A", "A", "B", "B"],
        ),
        (
            "credentials near expiry are exported again",
            vec![expiring("A"), lasting("B")],
            // B already replaced A, so refusing A exports nothing more.
            ["A", "B", "B", "B"],
        ),
        (
            "credentials without an expiry are reused until refused",
            vec![never("A"), never("B")],
            ["A", "A", "B", "B"],
        ),
    ];
    for (name, exported, expected) in cases {
        let source = AwsCliCredentials::canned(exported);
        let first = source.credentials().await.unwrap();
        let second = source.credentials().await.unwrap();
        let replaced = source.replace(&first).await.unwrap();
        let after = source.credentials().await.unwrap();
        assert_eq!(
            [&first, &second, &replaced, &after].map(AwsCredentials::access_key_id),
            expected,
            "{name}"
        );
    }
}
