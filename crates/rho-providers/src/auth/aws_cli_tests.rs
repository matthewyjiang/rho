use pretty_assertions::assert_eq;

use super::*;

// Covers: the CLI's ways of saying an SSO session needs a login count as
// expired, and refusals that a login would not fix do not.
// Owner: AWS CLI answers
#[test]
fn sso_session_expired_reads_the_clis_messages() {
    let cases = [
        (
            "The SSO session associated with this profile has expired or is otherwise invalid. To refresh this SSO session run aws sso login with the corresponding profile",
            true,
        ),
        (
            "Error when retrieving token from sso: Token has expired and refresh failed",
            true,
        ),
        (
            "Error loading SSO Token: Token for my-sso does not exist",
            true,
        ),
        ("The config profile (work) could not be found", false),
        (
            "Unable to locate credentials. You can configure credentials by running \"aws configure\".",
            false,
        ),
        ("", false),
    ];
    for (stderr, expected) in cases {
        assert_eq!(sso_session_expired(stderr), expected, "{stderr}");
    }
}

// Covers: a run that fails says how it ended in rho's words, and neither its
// message nor its Debug repeats what the CLI printed, on either stream.
// Owner: AWS CLI answers
#[tokio::test]
async fn a_failed_run_never_repeats_what_the_cli_printed() {
    let printed = |status, stderr: &str| {
        let stderr = format!("{stderr} hunter2");
        Ok(AwsCliOutput::new(
            status,
            b"hunter2".to_vec(),
            stderr.as_bytes(),
        ))
    };
    let cases = [
        (
            printed(Some(255), "credential_process failed:"),
            "`aws configure export-credentials --profile work` exited with status 255",
            AwsCliFailureKind::Failed,
        ),
        (
            printed(Some(255), "The SSO session has expired"),
            "`aws configure export-credentials --profile work` exited with status 255: the profile's SSO session expired",
            AwsCliFailureKind::SsoSessionExpired,
        ),
        (
            printed(None, ""),
            "`aws configure export-credentials --profile work` was stopped by a signal",
            AwsCliFailureKind::Failed,
        ),
        (
            Err(AwsCliError::NotFound),
            "the AWS CLI (`aws`) was not found on PATH; install AWS CLI v2 to sign Bedrock requests",
            AwsCliFailureKind::NotRun,
        ),
        (
            Err(AwsCliError::TimedOut(Duration::from_secs(60))),
            "`aws configure export-credentials --profile work` failed: it did not finish within 60 seconds",
            AwsCliFailureKind::Failed,
        ),
        (
            Err(AwsCliError::TooLong(65536)),
            "`aws configure export-credentials --profile work` failed: it printed over 65536 bytes",
            AwsCliFailureKind::Failed,
        ),
    ];
    for (answer, message, kind) in cases {
        let debug = format!("{answer:?}");
        assert!(!debug.contains("hunter2"), "{debug}");
        let run = AwsCliRun {
            arguments: [
                "configure",
                "export-credentials",
                "--format",
                "process",
                "--profile",
                "work",
            ]
            .map(str::to_owned)
            .into(),
            environment: None,
            deadline: Duration::from_secs(60),
            lines: None,
        };
        let cli = ScriptedCli(move |_: &AwsCliRun| answer.clone());
        assert_eq!(
            run_to_success(&cli, run).await,
            Err(AwsCliFailure {
                message: message.to_owned(),
                kind,
            })
        );
    }
}
