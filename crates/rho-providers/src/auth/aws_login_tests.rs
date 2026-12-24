use super::*;

fn refused(stderr: &str) -> Result<(), ExportFailure> {
    Err(ExportFailure::Refused(stderr.to_owned()))
}

const EXPIRED: &str = "The SSO session associated with this profile has expired or is otherwise invalid. To refresh this SSO session run aws sso login with the corresponding profile";

// Covers: an export that works ends the login; an expired SSO session runs
// `aws sso login` once and exports again; a second refusal, a refusal that
// is not about SSO, a CLI that cannot run, and a failed SSO login each end
// it with what went wrong.
// Owner: AWS login
#[test]
fn next_step_signs_in_to_sso_once_then_exports_again() {
    let export = |after_sso, result| Observed::Export { after_sso, result };
    let cases = [
        ("export works", export(false, Ok(())), Step::Done),
        (
            "export works after the SSO login",
            export(true, Ok(())),
            Step::Done,
        ),
        (
            "expired SSO session",
            export(false, refused(EXPIRED)),
            Step::SsoLogin,
        ),
        (
            "still expired after the SSO login",
            export(true, refused(EXPIRED)),
            Step::Fail(format!(
                "`aws configure export-credentials --profile work` failed: {EXPIRED}. The SSO login finished, but the profile still has no credentials."
            )),
        ),
        (
            "refused for another reason",
            export(false, refused("The config profile (work) could not be found")),
            Step::Fail(
                "`aws configure export-credentials --profile work` failed: The config profile (work) could not be found. Check the profile with `aws configure list`, or pick another."
                    .into(),
            ),
        ),
        (
            "refused without a word",
            export(false, refused("")),
            Step::Fail(
                "`aws configure export-credentials --profile work` failed. Check the profile with `aws configure list`, or pick another."
                    .into(),
            ),
        ),
        (
            "no CLI",
            export(false, Err(ExportFailure::Unrunnable("no aws".into()))),
            Step::Fail("no aws".into()),
        ),
        (
            "SSO login works",
            Observed::SsoLogin(Ok(())),
            Step::Export { after_sso: true },
        ),
        (
            "SSO login fails",
            Observed::SsoLogin(Err("`aws sso login` failed".into())),
            Step::Fail("`aws sso login` failed".into()),
        ),
    ];
    for (name, observed, expected) in cases {
        assert_eq!(next_step(Some("work"), observed), expected, "{name}");
    }
}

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

// Covers: listed profiles keep the CLI's order, drop blanks and duplicates,
// and drop a name that would read as a flag.
// Owner: AWS login
#[test]
fn profiles_are_read_from_list_profiles() {
    assert_eq!(
        parse_profiles(b"default\nwork\n\n--debug\nwork\n  sandbox  \n"),
        ["default", "work", "sandbox"]
    );
    for (profile, valid) in [("work", true), ("-x", false), ("", false), (" a", false)] {
        assert_eq!(validate_profile(profile).is_ok(), valid, "{profile:?}");
    }
}

#[cfg(unix)]
mod cli {
    use std::{
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
    };

    use super::*;

    /// A stand-in `aws` that exports credentials only once `sso login`
    /// ran, as an expired SSO profile does, printing the device code
    /// flow's output.
    fn fake_cli(dir: &Path, sso_works: bool) -> PathBuf {
        let marker = dir.join("signed-in");
        let script = dir.join("aws");
        let sso_exit = if sso_works { 0 } else { 1 };
        std::fs::write(
            &script,
            format!(
                r#"#!/bin/sh
case "$1 $2" in
  "configure list-profiles") printf 'default\nwork\n' ;;
  "configure get") echo eu-west-1 ;;
  "configure export-credentials")
    if [ -f '{marker}' ]; then
      echo '{{"Version":1,"AccessKeyId":"AKIDEXAMPLE","SecretAccessKey":"s"}}'
    else
      echo 'The SSO session associated with this profile has expired or is otherwise invalid.' >&2
      exit 255
    fi ;;
  "sso login")
    echo 'Please visit the following URL:'
    echo 'https://device.sso.us-east-1.amazonaws.com/'
    echo 'Then enter the code:'
    echo 'WXYZ-1234'
    echo 'https://device.sso.us-east-1.amazonaws.com/?user_code=WXYZ-1234'
    [ {sso_exit} = 0 ] && touch '{marker}'
    [ {sso_exit} = 0 ] || echo 'Login timed out' >&2
    exit {sso_exit} ;;
esac
"#,
                marker = marker.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    fn login(dir: &Path, sso_works: bool, env: &[(&str, &str)]) -> AwsLogin {
        let env = AwsEnvironment::read(|name| {
            env.iter()
                .find(|(set, _)| *set == name)
                .map(|(_, value)| (*value).to_owned())
                .or_else(|| (name == "PATH").then(|| std::env::var("PATH").unwrap()))
        });
        AwsLogin::with_program(env, fake_cli(dir, sso_works))
    }

    // Covers: an expired profile signs in through `aws sso login`, whose
    // device code reaches the prompt, then exports; a failed SSO login ends
    // the login with the CLI's words and no prompt is lost.
    // Owner: AWS login
    #[tokio::test]
    async fn sign_in_runs_sso_login_for_an_expired_profile() {
        for (sso_works, expected) in [
            (true, Ok(())),
            (
                false,
                Err(AwsLoginError::new(
                    "`aws sso login` failed: Login timed out",
                )),
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let aws = login(dir.path(), sso_works, &[]);
            let prompts = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&prompts);
            let result = aws
                .sign_in(Some("work"), InteractiveLoginMode::Device, move |prompt| {
                    seen.lock().unwrap().push(prompt)
                })
                .await;
            assert_eq!(result, expected, "sso works: {sso_works}");
            let prompts = prompts.lock().unwrap();
            assert_eq!(prompts.len(), 1, "sso works: {sso_works}");
            assert_eq!(prompts[0].user_code.as_deref(), Some("WXYZ-1234"));
        }
    }

    // Covers: profiles come from the CLI, and the default region from
    // AWS_REGION before the profile's own.
    // Owner: AWS login
    #[tokio::test]
    async fn lists_profiles_and_picks_the_default_region() {
        let dir = tempfile::tempdir().unwrap();
        let plain = login(dir.path(), true, &[]);
        assert_eq!(plain.profiles().await.unwrap(), ["default", "work"]);
        assert_eq!(
            plain.default_region(Some("work")).await.as_deref(),
            Some("eu-west-1")
        );
        let with_env = login(dir.path(), true, &[("AWS_REGION", "us-west-2")]);
        assert_eq!(
            with_env.default_region(Some("work")).await.as_deref(),
            Some("us-west-2")
        );
    }
}
