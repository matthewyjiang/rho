use std::sync::Mutex;

use futures_util::future::BoxFuture;
use pretty_assertions::assert_eq;

use super::*;
use crate::auth::aws_cli::{AwsCliError, AwsCliOutput};

const EXPIRED: &str =
    "The SSO session associated with this profile has expired or is otherwise invalid";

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

/// How the stand-in `aws` behaves. Every refusal prints `hunter2` too, as a
/// `credential_process` might print a secret.
#[derive(Clone, Copy, Debug)]
enum Behavior {
    /// Exports at once.
    SignedIn,
    /// The SSO session expired; `sso login` works, then exports work.
    Expired,
    /// The SSO session expired, and `sso login` shows its page, then fails.
    ExpiredAndLoginFails,
    /// The SSO session expired, and `sso login` fails before any page.
    ExpiredAndNoPage,
    /// The SSO session expired, and `sso login` says nothing.
    ExpiredAndSilent,
    /// Refuses for a reason a login would not fix.
    Broken,
    /// There is no `aws`.
    Missing,
}

struct FakeCli {
    behavior: Behavior,
    signed_in: Arc<Mutex<bool>>,
}

impl AwsCli for FakeCli {
    fn run(&self, run: AwsCliRun) -> BoxFuture<'static, Result<AwsCliOutput, AwsCliError>> {
        let (behavior, signed_in) = (self.behavior, Arc::clone(&self.signed_in));
        async move {
            let refused = |status, why: &str| {
                let stderr = format!("{why} hunter2");
                Ok(AwsCliOutput::new(
                    Some(status),
                    Vec::new(),
                    stderr.as_bytes(),
                ))
            };
            if matches!(behavior, Behavior::Missing) {
                return Err(AwsCliError::NotFound);
            }
            match run.arguments[0].as_str() {
                "configure" if run.arguments[1] == "get" => {
                    Ok(AwsCliOutput::new(Some(0), b"eu-west-1\n".to_vec(), b""))
                }
                "configure" if *signed_in.lock().unwrap() => Ok(AwsCliOutput::new(
                    Some(0),
                    br#"{"Version":1,"AccessKeyId":"AKIDEXAMPLE","SecretAccessKey":"s"}"#.to_vec(),
                    b"",
                )),
                "configure" => refused(
                    255,
                    match behavior {
                        Behavior::Broken => "credential_process failed:",
                        _ => EXPIRED,
                    },
                ),
                "sso" => {
                    match behavior {
                        Behavior::ExpiredAndSilent => std::future::pending().await,
                        Behavior::ExpiredAndNoPage => return refused(1, "no such session"),
                        _ => {}
                    }
                    let lines = run.lines.unwrap();
                    for line in [
                        "Please visit the following URL:",
                        "https://device.sso.us-east-1.amazonaws.com/",
                        "Then enter the code:",
                        "WXYZ-1234",
                        "https://device.sso.us-east-1.amazonaws.com/?user_code=WXYZ-1234",
                    ] {
                        lines.send(line.to_owned()).unwrap();
                    }
                    tokio::task::yield_now().await;
                    if matches!(behavior, Behavior::ExpiredAndLoginFails) {
                        return refused(1, "Login timed out");
                    }
                    *signed_in.lock().unwrap() = true;
                    Ok(AwsCliOutput::new(Some(0), Vec::new(), b""))
                }
                other => panic!("aws {other}"),
            }
        }
        .boxed()
    }
}

fn login_with(behavior: Behavior, region: Option<&str>) -> AwsLogin {
    AwsLogin {
        cli: Arc::new(FakeCli {
            behavior,
            signed_in: Arc::new(Mutex::new(matches!(behavior, Behavior::SignedIn))),
        }),
        env: AwsEnvironment::in_region(region),
    }
}

// Covers: working credentials finish with no prompt; an expired session
// prompts with the CLI's device code, then exports again; every failure ends
// in rho's words with the exit status, none of the CLI's; and an `sso login`
// that shows no page is given up on instead of waited for.
// Owner: AWS login
#[tokio::test(start_paused = true)]
async fn signs_in_through_sso_only_when_the_session_expired() {
    let cases = [
        (Behavior::SignedIn, None, Ok(())),
        (Behavior::Expired, Some("WXYZ-1234"), Ok(())),
        (
            Behavior::ExpiredAndLoginFails,
            Some("WXYZ-1234"),
            Err("`aws sso login --profile work` exited with status 1"),
        ),
        (
            Behavior::ExpiredAndNoPage,
            None,
            Err("`aws sso login --profile work` exited with status 1"),
        ),
        (
            Behavior::ExpiredAndSilent,
            None,
            Err("`aws sso login` showed no page to sign in on within 30 seconds; run it in a terminal to see why"),
        ),
        (
            Behavior::Broken,
            None,
            Err("`aws configure export-credentials --profile work` exited with status 255. Run `aws sts get-caller-identity --profile work` in a terminal to see why, or pick another profile"),
        ),
        (
            Behavior::Missing,
            None,
            Err("the AWS CLI (`aws`) was not found on PATH; install AWS CLI v2 to sign Bedrock requests"),
        ),
    ];
    for (behavior, code, expected) in cases {
        let aws = login_with(behavior, None);
        // Paused time only moves when nothing else can, so this bound is
        // reached only by a login that waits past its own.
        let login = tokio::time::timeout(Duration::from_secs(60), async {
            match aws.start(Some("work"), InteractiveLoginMode::Device).await {
                Ok(AwsLoginStart::SignedIn) => (None, Ok(())),
                Ok(AwsLoginStart::SsoLogin { prompt, finish }) => (prompt.user_code, finish.await),
                Err(error) => (None, Err(error)),
            }
        });
        let (prompted, ended) = login
            .await
            .unwrap_or_else(|_| panic!("{behavior:?} is still waiting"));
        assert_eq!(
            (
                prompted.as_deref(),
                ended.map_err(|error| error.to_string())
            ),
            (code, expected.map_err(str::to_owned)),
            "{behavior:?}"
        );
    }
}

// Covers: the default region comes from AWS_REGION before the profile's own,
// and only an export that works counts as signed in.
// Owner: AWS login
#[tokio::test]
async fn picks_the_default_region_and_reports_signed_in() {
    for (behavior, env, region, signed_in) in [
        (Behavior::SignedIn, None, Some("eu-west-1"), true),
        (
            Behavior::SignedIn,
            Some("us-west-2"),
            Some("us-west-2"),
            true,
        ),
        (Behavior::Expired, None, Some("eu-west-1"), false),
        (Behavior::Missing, None, None, false),
    ] {
        let aws = login_with(behavior, env);
        assert_eq!(
            (
                aws.default_region(Some("work")).await.as_deref(),
                aws.signed_in(Some("work")).await
            ),
            (region, signed_in),
            "{behavior:?} {env:?}"
        );
    }
}
