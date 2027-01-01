//! Read Claude Code authentication and binary state.
//!
//! Source of truth is `claude auth status` JSON from the Claude CLI bundled in
//! `claude-agent-acp` (run with `--cli`). Rho never stores these credentials;
//! it only reports what that CLI reports.
//!
//! Every status probe runs with the CLI's network blocked ([`STATUS_ARGS`]):
//! left open, the CLI may renew an expired sign-in or, refused, empty it.
//!
//! All probes are bounded: short timeout, capped stdout/stderr, and the child
//! is killed and awaited on timeout when the host allows it.

use std::{path::Path, time::Duration};

use serde::Deserialize;
use thiserror::Error;

use crate::ambient::{Ambient, PathOwner};
use crate::cli_runtime::{
    run_bounded_probe, run_bounded_probe_in, BoundedOutput, CliExecutable, ProbeError,
};
use crate::runtime_sign_in::SignInState;

#[cfg(all(test, unix))]
pub(crate) use crate::cli_runtime::{run_bounded_command_with_timeout, PROBE_OUTPUT_CAP_BYTES};

use super::{
    executable::{self, CLI},
    unattended::{self, ManagedPlaces},
};

/// Default wall-clock budget for status/version/logout probes.
///
/// Cold Claude starts and keychain access can exceed a few seconds. Ten seconds
/// stays bounded for UI probes while avoiding false timeouts on first launch.
/// Tests inject a shorter timeout via
/// [`crate::cli_runtime::run_bounded_command_with_timeout`].
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// `auth status` that leaves the stored sign-in as it is.
///
/// With an expired access token, a plain `auth status` in a new home, or the
/// first after an update, sends the refresh token and rewrites
/// `.credentials.json`; refused, it empties it. The status needs no network,
/// so these settings point the CLI at a closed port. `--settings` wins over
/// the environment and the user's settings, whose own proxy variables would
/// undo this otherwise: the CLI reads both spellings, so all four are needed.
/// Measured with Claude Code 2.1.355 against proxy variables set the wrong
/// way: 0 of 40 runs refreshed on Linux, and 0 of 15 each on macOS and
/// Windows; without these settings every run in a new home did. Only settings
/// an administrator manages win over it ([`ManagedPlaces`]).
pub const STATUS_ARGS: &[&str] = &[
    CLI,
    "--settings",
    r#"{"env":{"HTTPS_PROXY":"http://127.0.0.1:9","https_proxy":"http://127.0.0.1:9","NO_PROXY":"","no_proxy":""}}"#,
    "auth",
    "status",
];

/// Parsed `claude auth status` payload.
///
/// Every field except `logged_in` is optional. Claude Code's schema is not a
/// stable contract; missing account evidence disables daemon sign-out.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeAuthStatus {
    pub logged_in: bool,
    #[serde(default)]
    pub(crate) auth_method: Option<String>,
    #[serde(default)]
    pub(crate) api_provider: Option<String>,
    #[serde(default)]
    pub(crate) email: Option<String>,
    #[serde(default)]
    pub(crate) org_id: Option<String>,
    #[serde(default)]
    pub(crate) org_name: Option<String>,
    #[serde(default)]
    pub(crate) subscription_type: Option<String>,
    /// When the stored sign-in was said to end, in RFC 3339, for one that
    /// says; the CLI goes on reporting it signed in after that.
    #[serde(default)]
    pub(crate) login_expires_at: Option<serde_json::Value>,
}

/// Failures when probing the Claude Code binary or its auth state.
#[derive(Debug, Error)]
pub enum ClaudeAuthError {
    /// The adapter is not on the `PATH` `searched`, nor in the rho home.
    #[error(
        "claude code: {} not found on {searched}; install it with `{}` (or `bun add -g`)",
        executable::ADAPTER_PROGRAM,
        executable::INSTALL_COMMAND
    )]
    BinaryMissing { searched: PathOwner },
    /// Rho's own copy of the adapter is there, but not the Node.js it runs
    /// on.
    #[error(
        "claude code: {} needs Node.js, and `node` was not found on {searched}",
        executable::ADAPTER_PROGRAM
    )]
    NodeMissing { searched: PathOwner },
    #[error("claude code: {0}")]
    Probe(ProbeError),
    #[error("claude code: `{program}` exited with {status}")]
    ExitStatus {
        program: String,
        status: std::process::ExitStatus,
        stderr: String,
    },
    #[error("claude code: auth status output was not valid UTF-8")]
    InvalidUtf8,
    #[error("claude code: `{program}` produced no auth status output")]
    EmptyOutput { program: String },
    #[error("claude code: could not parse auth status JSON: {0}")]
    InvalidJson(#[from] serde_json::Error),
}

impl From<ProbeError> for ClaudeAuthError {
    fn from(error: ProbeError) -> Self {
        match error {
            // Of a probe in this process's environment; `query_in` names a
            // client's `PATH` itself.
            ProbeError::BinaryMissing => Self::BinaryMissing {
                searched: PathOwner::ThisProcess,
            },
            other => Self::Probe(other),
        }
    }
}

impl ClaudeAuthError {
    /// Whether the adapter cannot start here at all, so no sign-in or
    /// sign-out can run either.
    pub fn cannot_start(&self) -> bool {
        matches!(self, Self::BinaryMissing { .. } | Self::NodeMissing { .. })
    }

    /// Bounded stderr excerpt for UI notices. Empty when none is available.
    pub fn stderr_excerpt(&self) -> Option<&str> {
        match self {
            Self::ExitStatus { stderr, .. } if !stderr.is_empty() => Some(stderr.as_str()),
            _ => None,
        }
    }

    /// Short sanitized detail suitable for notices (already capped at read time).
    pub fn sanitized_detail(&self) -> String {
        match self {
            Self::ExitStatus { stderr, status, .. } => {
                if stderr.is_empty() {
                    format!("exit status {status}")
                } else {
                    stderr.chars().take(240).collect()
                }
            }
            other => other.to_string(),
        }
    }
}

impl ClaudeAuthStatus {
    /// What it says at `now`.
    fn state(&self, now: chrono::DateTime<chrono::Utc>) -> SignInState {
        if !self.logged_in {
            return SignInState::SignedOut;
        }
        let expires_at = self
            .login_expires_at
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
        match expires_at {
            Some(at) if at < now => SignInState::Expired,
            _ => SignInState::SignedIn,
        }
    }

    /// Only the stored Claude account, not an OAuth token, key, helper or
    /// third party (https://code.claude.com/docs/en/cli-reference#auth).
    /// Never trim or repair an identifier that will authorize a sign-out.
    fn account(&self, environment: &Ambient) -> Option<&str> {
        if !self.logged_in
            || self.auth_method.as_deref() != Some("claude.ai")
            || self
                .api_provider
                .as_deref()
                .is_some_and(|provider| provider != "firstParty")
            || [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_TOKEN",
            ]
            .iter()
            .any(|name| {
                environment
                    .read_os(name)
                    .is_some_and(|value| !value.is_empty())
            })
        {
            return None;
        }
        let email = self.email.as_deref()?;
        let (local, domain) = email.split_once('@')?;
        // A conservative ASCII mailbox, not arbitrary terminal or bidi text.
        let valid = !local.is_empty()
            && !local.starts_with('.')
            && !local.ends_with('.')
            && !local.contains("..")
            && local
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            && domain.contains('.')
            && domain.split('.').all(|part| {
                !part.is_empty()
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
        valid.then_some(email)
    }

    /// `claude code: signed in[ as EMAIL][ (PLAN)]`, the shared prefix of every
    /// signed-in summary.
    fn signed_in_summary(&self) -> String {
        format!("claude code: {}", self.account_summary())
    }

    /// `signed in[ as EMAIL][ (PLAN)]` for surfaces that already name the
    /// runtime, such as a doctor row.
    pub fn account_summary(&self) -> String {
        let mut summary = String::from("signed in");
        if let Some(email) = self.email.as_deref().filter(|value| !value.is_empty()) {
            summary.push_str(" as ");
            summary.push_str(email);
        }
        if let Some(subscription) = self
            .subscription_type
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            summary.push_str(" (");
            summary.push_str(subscription);
            summary.push(')');
        }
        summary
    }

    /// One-line summary for `/info`, `/doctor`, and login/logout notices.
    pub fn describe(&self) -> String {
        if !self.logged_in {
            return "claude code: not signed in - run /login claude-code".into();
        }
        let mut summary = self.signed_in_summary();
        summary.push_str(" - managed by Claude Code");
        summary
    }

    /// Post-login success copy that keeps ownership with Claude Code.
    pub fn describe_login_success(&self) -> String {
        format!(
            "{}\nManaged by Claude Code. Rho reads this state with `claude-agent-acp --cli auth status`.",
            self.signed_in_summary()
        )
    }
}

/// Snapshot used by `/info` and `/doctor`. Callers spawn the probe; they do not
/// await it on the event loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeProbeSnapshot {
    pub auth: Result<ClaudeAuthStatus, String>,
    pub version: Result<String, String>,
}

impl ClaudeProbeSnapshot {
    pub(crate) fn from_results(
        auth: Result<ClaudeAuthStatus, ClaudeAuthError>,
        version: Result<String, ClaudeAuthError>,
    ) -> Self {
        Self {
            auth: auth.map_err(|error| error.to_string()),
            version: version.map_err(|error| error.to_string()),
        }
    }

    pub fn auth_description(&self) -> String {
        match &self.auth {
            Ok(status) => status.describe(),
            Err(error) => error.clone(),
        }
    }
}

/// Run `claude auth status` (bundled CLI) and parse its JSON, for a person
/// who asked: unlike [`sign_in_status`], it runs whatever an administrator
/// set and on every system.
pub async fn query() -> Result<ClaudeAuthStatus, ClaudeAuthError> {
    let executable = executable::resolve(&Ambient::ThisProcess)?;
    query_in(&executable, &Ambient::ThisProcess).await
}

async fn query_in(
    executable: &CliExecutable,
    environment: &Ambient,
) -> Result<ClaudeAuthStatus, ClaudeAuthError> {
    let output = run_bounded_probe_in(executable, STATUS_ARGS, PROBE_TIMEOUT, environment)
        .await
        .map_err(|error| match error {
            ProbeError::BinaryMissing => ClaudeAuthError::BinaryMissing {
                searched: environment.path_owner(),
            },
            other => other.into(),
        })?;
    parse_auth_status_output(&executable.display(), &output)
}

/// The sign-in a session of `executable` in `environment` uses, for a check
/// nobody typed: it runs nothing where the stored sign-in might not stay as
/// it is.
pub(crate) async fn sign_in_status(
    executable: &CliExecutable,
    environment: &Ambient,
) -> (SignInState, Option<String>) {
    let Some(managed) = ManagedPlaces::of_this_system() else {
        return (SignInState::Unknown, None);
    };
    sign_in_status_in(&managed, unattended::store_is_open, executable, environment).await
}

/// [`sign_in_status`], with an administrator's settings in `managed`, and the
/// sign-in in a store that `store_is_open` tells of.
async fn sign_in_status_in(
    managed: &ManagedPlaces,
    store_is_open: impl FnOnce() -> bool,
    executable: &CliExecutable,
    environment: &Ambient,
) -> (SignInState, Option<String>) {
    if managed.may_apply(environment) || !store_is_open() {
        return (SignInState::Unknown, None);
    }
    match query_in(executable, environment).await {
        Ok(status) => (
            status.state(chrono::Utc::now()),
            status.account(environment).map(str::to_owned),
        ),
        Err(error) => {
            // The error may quote the program.
            tracing::debug!(target: "rho_coding_agent::claude_runtime::auth",
                timed_out = matches!(error, ClaudeAuthError::Probe(ProbeError::Timeout { .. })),
                "could not read Claude Code's sign-in"
            );
            (SignInState::Unknown, None)
        }
    }
}

/// Whether a session in `workspace` may sign in with what its project's
/// settings give it, which `auth status` does not tell of: with an API key in
/// a project's `env`, a turn worked and the status said signed out (measured
/// with Claude Code 2.1.355). The user's own settings, in their home folder,
/// it reads.
pub(crate) fn project_may_sign_in(workspace: &Path, environment: &Ambient) -> bool {
    let home = unattended::home(environment);
    workspace
        .ancestors()
        .take_while(|folder| Some(*folder) != home.as_deref())
        .flat_map(|folder| {
            ["settings.json", "settings.local.json"].map(|name| folder.join(".claude").join(name))
        })
        .any(|file| match std::fs::read(file) {
            Ok(settings) => serde_json::from_slice::<serde_json::Value>(&settings)
                .map_or(true, |settings| {
                    settings.get("env").is_some() || settings.get("apiKeyHelper").is_some()
                }),
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        })
}

/// Uses one resolved program and environment for both guarded checks and
/// the one mutation. No command output crosses this boundary.
pub async fn logout_account(
    executable: &CliExecutable,
    environment: &Ambient,
    expected: &str,
) -> rho_protocol::RuntimeLogoutOutcome {
    use rho_protocol::RuntimeLogoutOutcome as Outcome;
    let (state, account) = sign_in_status(executable, environment).await;
    if state == SignInState::Unknown {
        return Outcome::Unconfirmed;
    }
    if account.as_deref() != Some(expected) {
        return Outcome::AccountChanged;
    }

    let result = run_bounded_probe_in(executable, LOGOUT_ARGS, PROBE_TIMEOUT, environment).await;
    // Timeout means the process tree was stopped and its leader reaped.
    // Other probe errors don't establish that a mutation has finished.
    let timed_out = match result {
        Ok(_) => false,
        Err(ProbeError::Timeout { .. }) => true,
        Err(_) => return Outcome::Unconfirmed,
    };
    match sign_in_status(executable, environment).await.0 {
        SignInState::SignedOut => Outcome::SignedOut,
        SignInState::SignedIn | SignInState::Expired if !timed_out => Outcome::StillSignedIn,
        SignInState::Unknown | SignInState::SignedIn | SignInState::Expired => Outcome::Unconfirmed,
    }
}

const LOGOUT_ARGS: &[&str] = &[CLI, "auth", "logout"];

/// Run `claude auth logout`. Signs the user out of Claude Code globally.
///
/// Callers must treat a follow-up [`query`] as the source of truth for
/// signed-out state. A non-zero exit here is extra detail only.
pub async fn logout() -> Result<(), ClaudeAuthError> {
    let executable = executable::resolve(&Ambient::ThisProcess)?;
    logout_executable(&executable).await
}

pub(crate) async fn logout_executable(executable: &CliExecutable) -> Result<(), ClaudeAuthError> {
    let output = run_bounded_probe(executable, LOGOUT_ARGS, PROBE_TIMEOUT).await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(ClaudeAuthError::ExitStatus {
            program: executable.display(),
            status: output.status,
            stderr: output.stderr_lossy_trimmed(),
        })
    }
}

/// Probe the bundled CLI's `--version` for doctor diagnostics.
pub(crate) async fn version() -> Result<String, ClaudeAuthError> {
    let executable = executable::resolve(&Ambient::ThisProcess)?;
    version_executable(&executable).await
}

pub(crate) async fn version_executable(
    executable: &CliExecutable,
) -> Result<String, ClaudeAuthError> {
    let output = run_bounded_probe(executable, &[CLI, "--version"], PROBE_TIMEOUT).await?;
    if !output.status.success() {
        return Err(ClaudeAuthError::ExitStatus {
            program: executable.display(),
            status: output.status,
            stderr: output.stderr_lossy_trimmed(),
        });
    }
    let stdout = String::from_utf8(output.stdout).map_err(|_| ClaudeAuthError::InvalidUtf8)?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let version = first_nonempty_line(&stdout)
        .or_else(|| first_nonempty_line(&stderr))
        .unwrap_or("unknown version")
        .to_string();
    Ok(version)
}

/// Run status and version probes concurrently for idle `/info` and `/doctor`.
pub async fn probe_snapshot() -> ClaudeProbeSnapshot {
    let auth = query();
    let version = version();
    let (auth, version) = tokio::join!(auth, version);
    ClaudeProbeSnapshot::from_results(auth, version)
}

fn parse_auth_status_output(
    program: &str,
    output: &BoundedOutput,
) -> Result<ClaudeAuthStatus, ClaudeAuthError> {
    // Claude Code returns exit 1 with valid JSON when signed out:
    // `{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}`.
    // Prefer structurally valid status JSON over exit status so signed-out is
    // a normal `ClaudeAuthStatus`, not a probe failure.
    let stdout =
        String::from_utf8(output.stdout.clone()).map_err(|_| ClaudeAuthError::InvalidUtf8)?;
    let trimmed = stdout.trim();
    if !trimmed.is_empty() {
        return match serde_json::from_str::<ClaudeAuthStatus>(trimmed) {
            Ok(status) => Ok(status),
            // Non-empty stdout that is not auth status JSON is always a parse
            // error, even when the exit status is non-zero.
            Err(error) => Err(ClaudeAuthError::InvalidJson(error)),
        };
    }
    if !output.status.success() {
        return Err(ClaudeAuthError::ExitStatus {
            program: program.into(),
            status: output.status,
            stderr: output.stderr_lossy_trimmed(),
        });
    }
    Err(ClaudeAuthError::EmptyOutput {
        program: program.into(),
    })
}

fn first_nonempty_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// Notice shown before Rho hands the terminal to `claude auth login`.
pub fn login_handoff_notice() -> &'static str {
    "Rho is handing the terminal to Claude Code to sign in.\n\n\
Claude Code runs the sign-in and stores the credential. Rho never sees or \
stores your token. To sign out later, run `/logout claude-code` or \
`claude-agent-acp --cli auth logout` yourself.\n\n\
If you did not mean to sign in, stop the claude process from another \
terminal or close this prompt. Rho resumes when that process exits. \
There is no cancel key inside the Claude sign-in prompt."
}

/// Status printed on the main screen after Rho leaves the alternate buffer.
pub fn login_handoff_status() -> String {
    format!("Signing in to Claude Code…\n\n{}", login_handoff_notice())
}

/// Notice shown in the logout confirmation choice.
pub fn logout_confirm_description() -> &'static str {
    "This signs you out of Claude Code everywhere it is used, \
not only inside Rho. Rho does not store this credential and cannot delete a \
Rho token for it."
}

/// Login argv for suspended interactive handoff (fixed tokens only). These
/// are the adapter's own `claude-ai-login` terminal auth method.
pub fn login_args() -> &'static [&'static str] {
    &[CLI, "auth", "login", "--claudeai"]
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
