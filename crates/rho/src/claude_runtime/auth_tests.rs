use pretty_assertions::assert_eq;
#[cfg(unix)]
use tokio::process::Command;

use super::*;
#[cfg(unix)]
use crate::cli_runtime::ProbeError;

/// Stable system shell used by process tests.
///
/// Tests never exec a freshly written file: under parallel load Linux can
/// return `ETXTBSY` when a just-created script is still open for write
/// elsewhere. Script bodies live in argv (`/bin/sh -c <body> -- <args…>`).
#[cfg(unix)]
const STABLE_SH: &str = "/bin/sh";

/// Build a probe command that runs `body` under `/bin/sh -c` and appends the
/// auth argv after `--` so the script sees them as `$1`, `$2`, …
#[cfg(unix)]
fn sh_probe_command(body: &str, args: &[&str]) -> Command {
    let mut command = Command::new(STABLE_SH);
    command.arg("-c").arg(body).arg("--");
    command.args(args);
    command
}

#[cfg(unix)]
async fn run_sh_probe(body: &str, args: &[&str]) -> Result<BoundedOutput, ClaudeAuthError> {
    run_bounded_command_with_timeout(
        sh_probe_command(body, args),
        STABLE_SH.into(),
        PROBE_TIMEOUT,
    )
    .await
    .map_err(ClaudeAuthError::from)
}

#[cfg(unix)]
async fn query_sh(body: &str) -> Result<ClaudeAuthStatus, ClaudeAuthError> {
    let output = run_sh_probe(body, &["auth", "status"]).await?;
    parse_auth_status_output(STABLE_SH, &output)
}

#[cfg(unix)]
async fn logout_sh(body: &str) -> Result<(), ClaudeAuthError> {
    let output = run_sh_probe(body, &["auth", "logout"]).await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(ClaudeAuthError::ExitStatus {
            program: STABLE_SH.into(),
            status: output.status,
            stderr: output.stderr_lossy_trimmed(),
        })
    }
}

#[cfg(unix)]
#[tokio::test]
async fn query_program_parses_signed_in_status_json() {
    let status = query_sh(
        r#"
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  printf '%s\n' '{"loggedIn":true,"email":"someone@example.com","subscriptionType":"pro"}'
  exit 0
fi
echo "unexpected: $*" >&2
exit 1
"#,
    )
    .await
    .unwrap();
    assert_eq!(
        status,
        ClaudeAuthStatus {
            logged_in: true,
            auth_method: None,
            api_provider: None,
            email: Some("someone@example.com".into()),
            org_id: None,
            org_name: None,
            subscription_type: Some("pro".into()),
            login_expires_at: None,
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn query_program_accepts_valid_signed_out_json_on_nonzero_exit() {
    // Real `claude auth status` returns exit 1 with this shape when signed out.
    let status = query_sh(
        r#"
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  printf '%s\n' '{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}'
  exit 1
fi
exit 2
"#,
    )
    .await
    .unwrap();
    assert_eq!(
        status,
        ClaudeAuthStatus {
            logged_in: false,
            auth_method: Some("none".into()),
            api_provider: Some("firstParty".into()),
            email: None,
            org_id: None,
            org_name: None,
            subscription_type: None,
            login_expires_at: None,
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn query_program_rejects_malformed_json_on_nonzero_exit() {
    let error = query_sh(
        r#"
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  printf '%s\n' 'not-json'
  echo boom >&2
  exit 1
fi
exit 2
"#,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(error, ClaudeAuthError::InvalidJson(_)),
        "malformed stdout must stay InvalidJson, not ExitStatus: {error:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn query_program_reports_exit_status_when_stdout_empty_on_nonzero_exit() {
    let error = query_sh(
        r#"
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  echo boom >&2
  exit 1
fi
exit 2
"#,
    )
    .await
    .unwrap_err();
    match error {
        ClaudeAuthError::ExitStatus { stderr, .. } => assert_eq!(stderr, "boom"),
        other => panic!("expected ExitStatus, got {other:?}"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn query_program_rejects_oversized_stdout() {
    let oversized = PROBE_OUTPUT_CAP_BYTES + 1;
    let body = format!(
        r#"
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  # Emit more than the probe cap without sleeping.
  head -c {oversized} /dev/zero
  exit 0
fi
exit 1
"#
    );
    let error = query_sh(&body).await.unwrap_err();
    match error {
        ClaudeAuthError::Probe(ProbeError::OutputTooLarge { stream, cap, .. }) => {
            assert_eq!(stream, "stdout");
            assert_eq!(cap, PROBE_OUTPUT_CAP_BYTES);
        }
        other => panic!("expected OutputTooLarge, got {other:?}"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn query_program_reports_missing_binary() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing-claude-agent-acp");
    // The probe spawn path when the program image is absent.
    let mut command = Command::new(&missing);
    command.args(["auth", "status"]);
    let spawn_error =
        run_bounded_command_with_timeout(command, missing.display().to_string(), PROBE_TIMEOUT)
            .await
            .unwrap_err();
    assert!(spawn_error.is_binary_missing());
}

#[cfg(unix)]
#[tokio::test]
async fn logout_then_status_is_source_of_truth_even_on_nonzero_exit() {
    let directory = tempfile::tempdir().unwrap();
    let state = directory.path().join("state");
    std::fs::write(&state, "in").unwrap();
    let body = format!(
        r#"
STATE="{state}"
if [ "$1" = "auth" ] && [ "$2" = "logout" ]; then
  printf 'out' > "$STATE"
  echo boom >&2
  exit 7
fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  if [ "$(cat "$STATE")" = "out" ]; then
    printf '%s\n' '{{"loggedIn":false}}'
  else
    printf '%s\n' '{{"loggedIn":true,"email":"x@y.z"}}'
  fi
  exit 0
fi
exit 1
"#,
        state = state.display()
    );

    let logout_error = logout_sh(&body).await.unwrap_err();
    assert!(matches!(logout_error, ClaudeAuthError::ExitStatus { .. }));
    assert_eq!(logout_error.stderr_excerpt(), Some("boom"));

    let status = query_sh(&body).await.unwrap();
    assert!(
        !status.logged_in,
        "status after failed logout child must still report signed out"
    );
}

/// A stand-in for `claude-agent-acp`, whose `auth status` runs `body`, and
/// the environment a client's session runs it in.
#[cfg(target_os = "linux")]
struct StandIn {
    root: tempfile::TempDir,
}

#[cfg(target_os = "linux")]
impl StandIn {
    fn new(body: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("home/.claude")).unwrap();
        let script = format!("printf '%s\\n' \"$@\" > \"$HOME/args\"\n{body}\n");
        std::fs::write(root.path().join("adapter"), script).unwrap();
        Self { root }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.root.path().join(name)
    }

    /// The check's answer, with `variables` set in the client's environment.
    async fn state(&self, variables: &[(&str, &str)]) -> SignInState {
        // Read by a stable shell, never executed itself (see `STABLE_SH`).
        let adapter =
            CliExecutable::interpreted(STABLE_SH.into(), vec![self.path("adapter").into()]);
        let home = self.path("home");
        let base = [("HOME", home.to_str().unwrap()), ("PATH", "/usr/bin:/bin")];
        let environment = Ambient::client(&[&base, variables].concat());
        sign_in_state_managed_in(
            &[&self.path("managed"), &self.path("windows")],
            &adapter,
            &environment,
        )
        .await
    }

    /// The arguments its last run got, a line each, if it ran.
    fn args(&self) -> Option<String> {
        std::fs::read_to_string(self.path("home/args")).ok()
    }
}

// Covers: what each answer of the CLI says of the sign-in, and that it is
// always asked with its network blocked: without these exact settings a check
// may renew or empty the user's stored sign-in.
// Owner: Claude Code's sign-in check.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_sign_in_is_read_with_the_network_blocked() {
    let cases = [
        (
            r#"{"loggedIn":false,"loginExpiresAt":null}"#,
            1,
            SignInState::SignedOut,
        ),
        (
            r#"{"loggedIn":true,"loginExpiresAt":null}"#,
            0,
            SignInState::SignedIn,
        ),
        (
            r#"{"loggedIn":true,"loginExpiresAt":"2999-01-01T00:00:00.000Z"}"#,
            0,
            SignInState::SignedIn,
        ),
        (
            r#"{"loggedIn":true,"loginExpiresAt":"2020-01-01T00:00:00.000Z"}"#,
            0,
            SignInState::Expired,
        ),
        // A shape this rho does not know says nothing about the date.
        (
            r#"{"loggedIn":true,"loginExpiresAt":17}"#,
            0,
            SignInState::SignedIn,
        ),
        ("not json", 1, SignInState::Unknown),
        ("", 1, SignInState::Unknown),
    ];
    for (answer, exit, expected) in cases {
        let adapter = StandIn::new(&format!("printf '%s' '{answer}'\nexit {exit}"));
        assert_eq!(adapter.state(&[]).await, expected, "{answer}");
        assert_eq!(
            adapter.args().as_deref(),
            Some(concat!(
                "--cli\n--settings\n",
                r#"{"env":{"HTTPS_PROXY":"http://127.0.0.1:9","https_proxy":"http://127.0.0.1:9","NO_PROXY":"","no_proxy":""}}"#,
                "\nauth\nstatus\n"
            ))
        );
    }
}

// Covers: the CLI is not run at all where settings that would undo the
// blocked network may apply.
// Owner: Claude Code's sign-in check.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_sign_in_is_not_checked_under_managed_settings() {
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("remote-settings.json"), "{}").unwrap();
    let elsewhere = elsewhere.path().to_str().unwrap();
    let cases = [
        (Some("managed/managed-settings.json"), None),
        (Some("managed/managed-settings.d/10-proxy.json"), None),
        (Some("windows/managed-settings.json"), None),
        (Some("home/.claude/remote-settings.json"), None),
        (None, Some(("CLAUDE_CONFIG_DIR", elsewhere))),
        (
            None,
            Some(("CLAUDE_CODE_MANAGED_SETTINGS_PATH", "/srv/claude")),
        ),
        (
            None,
            Some(("CLAUDE_CODE_REMOTE_SETTINGS_PATH", "/srv/remote.json")),
        ),
    ];
    for (file, variable) in cases {
        let adapter = StandIn::new(r#"printf '%s' '{"loggedIn":false}'"#);
        if let Some(file) = file.map(|file| adapter.path(file)) {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "{}").unwrap();
        }
        assert_eq!(
            (adapter.state(variable.as_slice()).await, adapter.args()),
            (SignInState::Unknown, None),
            "{file:?} {variable:?}"
        );
    }
}

// Covers: a CLI that never answers leaves the sign-in unknown instead of
// failing the check. The paused clock runs out the probe's budget at once.
// Owner: Claude Code's sign-in check.
#[cfg(target_os = "linux")]
#[tokio::test(start_paused = true)]
async fn a_cli_that_hangs_leaves_the_sign_in_unknown() {
    let adapter = StandIn::new("exec sleep 600");
    assert_eq!(adapter.state(&[]).await, SignInState::Unknown);
}
