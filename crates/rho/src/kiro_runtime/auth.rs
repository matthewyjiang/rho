//! `kiro-cli`'s install and sign-in state, as `/login kiro`, `/doctor` and
//! `/info` report it, and as `rho/runtime/list` last saw it, without
//! waiting ([`signed_out`]).
//!
//! `kiro-cli` owns its sign-in (`kiro-cli login`, which `/login kiro` and
//! `rho login kiro` hand the terminal to); Rho never stores or reads the
//! token. None of this stops a run: a signed-out Kiro refuses the session
//! itself, which the run then reports ([`super::policy`]), and a kind of
//! sign-in Rho does not know may well work.
//!
//! `kiro-cli whoami` names the account, so nothing here shows or logs what
//! it printed.

use std::time::Duration;

use agent_client_protocol::{Error, ErrorCode};

use crate::{
    cli_runtime::{run_bounded_probe_in, signed_out::SignedOutHints, CliExecutable},
    runtime_sign_in::SignInState,
    session_environment::Ambient,
};

use super::executable::{self, KiroExecutableError, KIRO_PROGRAM};

/// Same budget as the Claude, agy and Devin probes: cold starts and
/// keychain access can take seconds.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// `kiro-cli`'s arguments to sign in; it asks how itself.
pub(crate) const LOGIN_ARGS: &[&str] = &["login"];

/// The sign-in command line, as a person reads it.
pub(crate) const LOGIN_COMMAND: &str = "kiro-cli login";

/// Why nobody is signed in to Kiro, and how to sign in.
const NOT_SIGNED_IN: &str =
    "kiro is not signed in: run /login kiro, or `kiro-cli login` in a shell";

/// `kiro-cli`'s words when nobody is signed in: "error: You are not logged
/// in, please log in with kiro-cli login" (2.36.0) or "Not logged in. Set the
/// KIRO_API_KEY …" (3.1.0).
const NOT_LOGGED_IN: &str = "not logged in";

/// Kiro's own words, or error types, for refusing a request because nobody
/// is signed in. Its code for it, -32000, also stands for other refusals,
/// such as a session it does not know.
const SIGN_IN_WANTED: [&str; 4] = [
    NOT_LOGGED_IN,
    "authentication required",
    "not signed in",
    "sign in to kiro",
];
const SIGN_IN_ERROR_TYPES: [&str; 2] = ["ModelRegistryUnauthenticatedError", "SignInRequiredError"];

/// Whether `refused` says nobody is signed in.
pub(super) fn wants_sign_in(refused: &Error) -> bool {
    let said = refused.message.to_lowercase();
    let error_type = refused
        .data
        .as_ref()
        .and_then(|data| data["errorType"].as_str());
    let says_so = SIGN_IN_WANTED.iter().any(|words| said.contains(words));
    (refused.code == ErrorCode::AUTH_REQUIRED && says_so)
        || error_type.is_some_and(|name| SIGN_IN_ERROR_TYPES.contains(&name))
}

/// What `kiro-cli whoami` says about sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SignIn {
    In,
    Out,
    /// It failed otherwise, or said something Rho does not understand.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KiroStatus {
    /// For display only; `None` when `kiro-cli --version` gave none.
    pub(crate) version: Option<String>,
    pub(crate) sign_in: SignIn,
}

impl KiroStatus {
    /// `kiro-cli` with its version, when it gave one.
    pub(crate) fn program(&self) -> String {
        match &self.version {
            Some(version) => format!("{KIRO_PROGRAM} {version}"),
            None => KIRO_PROGRAM.to_owned(),
        }
    }

    /// One-line summary for `/info` and `/doctor`.
    pub(crate) fn description(&self) -> String {
        match self.sign_in {
            SignIn::In => format!("{} signed in", self.program()),
            SignIn::Out => "not signed in - run /login kiro".into(),
            SignIn::Unknown => {
                format!("{} installed, sign-in unknown", self.program())
            }
        }
    }
}

/// Reads `kiro-cli whoami`'s outcome. Signed out takes both a failure and
/// kiro-cli's own words for it.
fn classify(succeeded: bool, output: &str) -> SignIn {
    let says_signed_out = output.to_lowercase().contains(NOT_LOGGED_IN);
    match (succeeded, says_signed_out) {
        (true, false) => SignIn::In,
        (false, true) => SignIn::Out,
        (true, true) | (false, false) => SignIn::Unknown,
    }
}

/// Probe the `kiro-cli` on `PATH`.
pub(crate) async fn query() -> Result<KiroStatus, KiroExecutableError> {
    let environment = Ambient::ThisProcess;
    let kiro = executable::resolve(&environment)?;
    let (version, sign_in) =
        tokio::join!(version(&kiro, &environment), sign_in(&kiro, &environment));
    Ok(KiroStatus { version, sign_in })
}

/// The last sign-in hint, without waiting for `kiro-cli`.
pub(crate) fn signed_out(kiro: &CliExecutable, environment: &Ambient) -> Option<String> {
    static HINTS: SignedOutHints = SignedOutHints::new(KIRO_PROGRAM, |kiro, environment| {
        Box::pin(async move { sign_in(&kiro, &environment).await == SignIn::Out })
    });
    HINTS
        .signed_out(kiro, environment)
        .then(|| NOT_SIGNED_IN.to_owned())
}

/// `rho login kiro`: hand this terminal to `kiro-cli login`.
pub(crate) async fn login() -> anyhow::Result<()> {
    let kiro = executable::resolve(&Ambient::ThisProcess)?;
    let status = kiro
        .try_command(LOGIN_ARGS.iter().copied())?
        .status()
        .await?;
    anyhow::ensure!(
        status.success(),
        "could not sign in to kiro: `{LOGIN_COMMAND}` exited with {status}"
    );
    Ok(())
}

/// What `kiro-cli whoami` says now, as every agent's sign-in is told.
pub(crate) async fn sign_in_state(kiro: &CliExecutable, environment: &Ambient) -> SignInState {
    match sign_in(kiro, environment).await {
        SignIn::In => SignInState::SignedIn,
        SignIn::Out => SignInState::SignedOut,
        SignIn::Unknown => SignInState::Unknown,
    }
}

async fn sign_in(kiro: &CliExecutable, environment: &Ambient) -> SignIn {
    match run_bounded_probe_in(kiro, &["whoami"], PROBE_TIMEOUT, environment).await {
        Ok(output) => {
            let mut said = String::from_utf8_lossy(&output.stdout).into_owned();
            said.push_str(&String::from_utf8_lossy(&output.stderr));
            classify(output.status.success(), &said)
        }
        Err(_) => SignIn::Unknown,
    }
}

/// `kiro-cli --version`, without the program name it starts with.
async fn version(kiro: &CliExecutable, environment: &Ambient) -> Option<String> {
    let output = run_bounded_probe_in(kiro, &["--version"], PROBE_TIMEOUT, environment)
        .await
        .ok()
        .filter(|output| output.status.success())?;
    let said = String::from_utf8_lossy(&output.stdout);
    let line = said.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(
        line.strip_prefix(KIRO_PROGRAM)
            .map_or(line, str::trim_start)
            .to_owned(),
    )
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
