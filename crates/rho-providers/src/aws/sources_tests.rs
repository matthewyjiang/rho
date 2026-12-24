use pretty_assertions::assert_eq;

use super::*;

#[test]
fn splits_a_command_line_without_a_shell() {
    let cases = [
        ("helper --json", Some(vec!["helper", "--json"])),
        (
            "  'my helper'  \"a b\" c",
            Some(vec!["my helper", "a b", "c"]),
        ),
        ("helper ''", Some(vec!["helper", ""])),
        ("helper 'open", None),
    ];
    for (command, expected) in cases {
        assert_eq!(
            split_command(command),
            expected.map(|words| words.into_iter().map(String::from).collect::<Vec<_>>()),
            "{command}"
        );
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
            r#"{"Version":2,"AccessKeyId":"AKID","SecretAccessKey":"s"}"#,
            Err("AWS credential_process printed version 2; only version 1 is supported"),
        ),
        (
            "not json",
            Err("AWS credential_process did not print version 1 credentials JSON"),
        ),
    ];
    for (stdout, expected) in cases {
        let parsed = parse_process_output(stdout.as_bytes()).map_err(|error| match error {
            ModelError::Credentials(message) => message,
            other => panic!("{other}"),
        });
        assert_eq!(parsed, expected.map_err(String::from), "{stdout}");
    }
}

#[test]
fn fetches_container_credentials_only_from_trusted_addresses() {
    let cases = [
        (
            "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
            "/v2/credentials/id",
            Some("http://169.254.170.2/v2/credentials/id"),
        ),
        (
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
            "http://127.0.0.1:9000/creds",
            Some("http://127.0.0.1:9000/creds"),
        ),
        (
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
            "http://[fd00:ec2::23]/creds",
            Some("http://[fd00:ec2::23]/creds"),
        ),
        (
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
            "https://creds.example.test/",
            Some("https://creds.example.test/"),
        ),
        (
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
            "http://example.test/creds",
            None,
        ),
        (
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
            "http://10.0.0.1/creds",
            None,
        ),
    ];
    for (variable, value, expected) in cases {
        let env = AwsEnvironment::read(|name| (name == variable).then(|| value.to_owned()));
        let endpoint = container_endpoint(&env).map(|url| url.map(String::from));
        match expected {
            Some(url) => assert_eq!(endpoint.ok(), Some(Some(url.to_owned())), "{value}"),
            None => assert!(endpoint.is_err(), "{value}"),
        }
    }
}

#[test]
fn finds_the_valid_sso_token_for_the_start_url() {
    let dir = tempfile::tempdir().unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(1_893_456_000);
    for (file, start_url, token, expires_at) in [
        (
            "expired.json",
            "https://a.test/start",
            "old",
            "2029-12-31T23:00:00Z",
        ),
        (
            "other.json",
            "https://b.test/start",
            "other",
            "2030-01-01T01:00:00Z",
        ),
        (
            "valid.json",
            "https://a.test/start",
            "fresh",
            "2030-01-01T01:00:00Z",
        ),
    ] {
        std::fs::write(
            dir.path().join(file),
            serde_json::json!({"startUrl": start_url, "accessToken": token, "expiresAt": expires_at})
                .to_string(),
        )
        .unwrap();
    }
    assert_eq!(
        (
            cached_sso_token(dir.path(), "https://a.test/start", now).as_deref(),
            cached_sso_token(dir.path(), "https://c.test/start", now),
        ),
        (Some("fresh"), None)
    );
}
