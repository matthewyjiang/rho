use super::*;

const EXPIRED: &str = "The SSO session associated with this profile has expired or is otherwise invalid. To refresh this SSO session run aws sso login with the corresponding profile";

// Covers: the CLI's ways of saying an SSO session needs a login count as
// expired, and refusals that a login would not fix do not.
// Owner: AWS login
#[test]
fn sso_session_expired_reads_the_clis_messages() {
    let cases = [
        (EXPIRED, true),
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

/// A name, the CLI's lines, the prompt they give as fed, and once settled.
type PromptCase<'a> = (
    &'a str,
    &'a [&'a str],
    Option<LoginPrompt>,
    Option<LoginPrompt>,
);

// Covers: the device code flow's output becomes a device-code prompt with
// the prefilled page as soon as that page arrives; the authorization code
// flow's single URL becomes a browser prompt once the output settles; text
// that is neither yields nothing.
// Owner: AWS login
#[test]
fn sso_prompt_parser_reads_both_flows() {
    let device = [
        "Browser will not be automatically opened.",
        "Please visit the following URL:",
        "",
        "https://device.sso.us-east-1.amazonaws.com/",
        "",
        "Then enter the code:",
        "",
        "ABCD-EFGH",
        "",
        "Alternatively, you may visit the following URL which will autofill the code upon loading:",
        "https://device.sso.us-east-1.amazonaws.com/?user_code=ABCD-EFGH",
    ];
    let browser = [
        "Browser will not be automatically opened.",
        "Please visit the following URL:",
        "",
        "https://oidc.us-east-1.amazonaws.com/authorize?response_type=code&client_id=x&redirect_uri=http%3A%2F%2F127.0.0.1%3A4321%2Foauth%2Fcallback",
    ];
    let cases: [PromptCase; 3] = [
        (
            "device code",
            &device,
            Some(LoginPrompt::device_code(
                "https://device.sso.us-east-1.amazonaws.com/",
                "ABCD-EFGH",
                Some("https://device.sso.us-east-1.amazonaws.com/?user_code=ABCD-EFGH".into()),
                "Open this URL, enter the code, and approve the AWS CLI's sign-in.",
            )),
            None,
        ),
        (
            "authorization code",
            &browser,
            None,
            Some(LoginPrompt::browser_flow(
                browser[3],
                "Open this URL and approve the AWS CLI's sign-in.",
            )),
        ),
        (
            "no URL",
            &["Successfully logged into Start URL"],
            None,
            None,
        ),
    ];
    for (name, lines, fed, settled) in cases {
        let mut parser = SsoPromptParser::default();
        let from_lines = lines.iter().find_map(|line| parser.feed(line));
        assert_eq!(from_lines, fed, "{name}: fed");
        if fed.is_none() {
            assert_eq!(parser.settle(), settled, "{name}: settled");
        }
    }
}

// Covers: the CLI never opens a browser, the device flow asks for the device
// code, and the profile is named only when one was chosen.
// Owner: AWS login
#[test]
fn sso_login_arguments_follow_the_flow_and_profile() {
    let cases = [
        (
            None,
            InteractiveLoginMode::Browser,
            vec!["sso", "login", "--no-browser"],
        ),
        (
            Some("work"),
            InteractiveLoginMode::Device,
            vec![
                "sso",
                "login",
                "--no-browser",
                "--use-device-code",
                "--profile",
                "work",
            ],
        ),
    ];
    for (profile, mode, expected) in cases {
        assert_eq!(sso_login_arguments(profile, mode), expected);
    }
}

// Covers: a name that would read as a flag is no profile.
// Owner: AWS login
#[test]
fn a_profile_is_never_a_flag() {
    for (profile, valid) in [("work", true), ("-x", false), ("", false), (" a", false)] {
        assert_eq!(validate_profile(profile).is_ok(), valid, "{profile:?}");
    }
}

#[cfg(unix)]
mod cli {
    use std::{os::unix::fs::PermissionsExt, path::Path};

    use super::*;

    /// How the stand-in `aws` behaves.
    #[derive(Clone, Copy, Debug)]
    enum Cli {
        /// Exports at once.
        SignedIn,
        /// The SSO session expired; `sso login` works, then exports work.
        Expired,
        /// The SSO session expired, and `sso login` fails.
        ExpiredAndLoginFails,
        /// Refuses for a reason a login would not fix.
        Broken,
    }

    fn fake_cli(dir: &Path, cli: Cli) -> AwsLogin {
        let marker = dir.join("signed-in");
        if matches!(cli, Cli::SignedIn) {
            std::fs::write(&marker, "").unwrap();
        }
        let (sso_exit, export_refusal) = match cli {
            Cli::ExpiredAndLoginFails => (1, EXPIRED),
            Cli::Broken => (0, "The config profile (work) could not be found"),
            Cli::SignedIn | Cli::Expired => (0, EXPIRED),
        };
        let script = dir.join("aws");
        std::fs::write(
            &script,
            format!(
                r#"#!/bin/sh
case "$1 $2" in
  "configure get") echo eu-west-1 ;;
  "configure export-credentials")
    if [ -f '{marker}' ]; then
      echo '{{"Version":1,"AccessKeyId":"AKIDEXAMPLE","SecretAccessKey":"s"}}'
    else
      echo '{export_refusal}' >&2
      exit 255
    fi ;;
  "sso login")
    echo 'Please visit the following URL:'
    echo 'https://device.sso.us-east-1.amazonaws.com/'
    echo 'Then enter the code:'
    echo 'WXYZ-1234'
    echo 'https://device.sso.us-east-1.amazonaws.com/?user_code=WXYZ-1234'
    if [ {sso_exit} = 0 ]; then touch '{marker}'; else echo 'Login timed out' >&2; fi
    exit {sso_exit} ;;
esac
"#,
                marker = marker.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        AwsLogin::with_program(AwsEnvironment::default(), script)
    }

    /// How a login went: whether it prompted, with which code, and its end.
    async fn sign_in(aws: &AwsLogin) -> (Option<String>, Result<(), AwsLoginError>) {
        match aws.start(Some("work"), InteractiveLoginMode::Device).await {
            Ok(AwsLoginStart::SignedIn) => (None, Ok(())),
            Ok(AwsLoginStart::SsoLogin { prompt, finish }) => (prompt.user_code, finish.await),
            Err(error) => (None, Err(error)),
        }
    }

    // Covers: working credentials finish with no prompt; an expired session
    // prompts with the CLI's device code, then exports again; a failed SSO
    // login and a refusal a login would not fix end with the CLI's words.
    // Owner: AWS login
    #[tokio::test]
    async fn signs_in_through_sso_only_when_the_session_expired() {
        let cases = [
            (Cli::SignedIn, None, Ok(())),
            (Cli::Expired, Some("WXYZ-1234"), Ok(())),
            (
                Cli::ExpiredAndLoginFails,
                Some("WXYZ-1234"),
                Err("`aws sso login` failed: Login timed out".to_owned()),
            ),
            (
                Cli::Broken,
                None,
                Err("`aws configure export-credentials --profile work` failed: The config profile (work) could not be found. Check the profile with `aws configure list`, or pick another".to_owned()),
            ),
        ];
        for (cli, code, expected) in cases {
            let dir = tempfile::tempdir().unwrap();
            let (prompted, ended) = sign_in(&fake_cli(dir.path(), cli)).await;
            assert_eq!(
                (
                    prompted.as_deref(),
                    ended.map_err(|error| error.to_string())
                ),
                (code, expected),
                "{cli:?}"
            );
        }
    }

    // Covers: the default region comes from AWS_REGION before the
    // profile's own, and an export that works counts as signed in.
    // Owner: AWS login
    #[tokio::test]
    async fn picks_the_default_region_and_reports_signed_in() {
        let dir = tempfile::tempdir().unwrap();
        let aws = fake_cli(dir.path(), Cli::SignedIn);
        assert_eq!(
            aws.default_region(Some("work")).await.as_deref(),
            Some("eu-west-1")
        );
        let with_env = AwsLogin {
            env: AwsEnvironment::read(|name| (name == "AWS_REGION").then(|| "us-west-2".into())),
            ..aws.clone()
        };
        assert_eq!(
            with_env.default_region(Some("work")).await.as_deref(),
            Some("us-west-2")
        );
        assert!(aws.signed_in(Some("work")).await);
        let other = tempfile::tempdir().unwrap();
        let expired = fake_cli(other.path(), Cli::Expired);
        assert!(!expired.signed_in(Some("work")).await);
    }
}
