//! Devin CLI install and sign-in state, as `/login devin`, `/doctor` and
//! `/info` report it, as each Devin run checks before it starts
//! ([`refusal`]), and as `rho/runtime/list` last saw it, without waiting
//! ([`signed_out`]).
//!
//! The Devin CLI owns its sign-in (`devin auth login`, which `/login devin`
//! and `rho login devin` hand the terminal to), which `devin acp --cloud`
//! uses; Rho never stores or reads the token. Two
//! bounded probes read the state, neither of which starts a cloud session:
//! `devin --version`, and `devin auth status`, whose first line says who is
//! signed in. Rho reads that line alone: the rest names the account.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use futures_util::FutureExt;
use thiserror::Error;
use tokio::task::JoinHandle;

use crate::cli_runtime::{run_bounded_probe, run_bounded_probe_in, CliExecutable, ProbeError};
use crate::session_environment::Ambient;

use super::executable::{self, DevinExecutableError, LoginFlow, DEVIN_PROGRAM};

/// Same budget as the Claude and agy probes: cold starts and keychain
/// access can take seconds. `devin auth status` took 0.8 s (Devin CLI
/// 3000.16.16).
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DevinStatus {
    pub(crate) version: String,
    pub(crate) signed_in: bool,
}

#[derive(Debug, Error)]
pub(crate) enum DevinProbeError {
    #[error(transparent)]
    Missing(#[from] DevinExecutableError),
    #[error("devin: {0}")]
    Probe(#[from] ProbeError),
    /// Only the first line of the output: the rest may name the account.
    #[error("devin: `{DEVIN_PROGRAM} {command}` exited with {status}: {first_line}")]
    ExitStatus {
        command: &'static str,
        status: std::process::ExitStatus,
        first_line: String,
    },
    #[error("devin: `{DEVIN_PROGRAM} auth status` said neither signed in nor out: {first_line}")]
    UnknownAuthStatus { first_line: String },
}

impl DevinStatus {
    /// One-line summary for `/info` and `/doctor`.
    pub(crate) fn description(&self) -> String {
        if self.signed_in {
            format!("devin {} signed in", self.version)
        } else {
            "not signed in - run /login devin".into()
        }
    }
}

/// What `devin auth status`'s first line says about sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthStatus {
    SignedIn,
    SignedOut,
    Unknown,
}

/// Devin CLI 3000.16.16 starts its status with "Logged in (via Devin)."
/// for a Devin account, the only kind `devin acp --cloud` takes; signed out
/// it says "Not logged in". Anything else, such as another kind of login,
/// is not evidence either way.
fn classify_auth_status(first_line: &str) -> AuthStatus {
    if first_line.starts_with("Logged in (via Devin)") {
        AuthStatus::SignedIn
    } else if first_line.starts_with("Not logged in") {
        AuthStatus::SignedOut
    } else {
        AuthStatus::Unknown
    }
}

/// The first nonblank line of `bytes`.
fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// Probe the `devin` on `PATH`.
pub(crate) async fn query() -> Result<DevinStatus, DevinProbeError> {
    let devin = executable::resolve(&Ambient::ThisProcess)?;
    let version = version(&devin).await?;
    let signed_in = signed_in(&devin, &Ambient::ThisProcess).await?;
    Ok(DevinStatus { version, signed_in })
}

/// Why a run must not start: the run's `devin` would run with nobody signed
/// in, as `devin auth status` says in `environment`, the one the run's
/// agent runs in. `None` when it is signed in, or the status cannot be
/// read, which the run then meets on its own. The probe costs a run 0.1 to
/// 0.9 s (Devin CLI 3000.16.16: 0.09 s signed out, 0.20 to 0.89 s signed
/// in), against the 1.7 s Devin took to take a new session's first prompt.
pub(crate) async fn refusal(environment: &Ambient) -> Option<String> {
    let devin = executable::resolve(environment).ok()?;
    match signed_in(&devin, environment).await {
        Ok(false) => Some(format!("{NOT_SIGNED_IN}, then try again")),
        Ok(true) | Err(_) => None,
    }
}

/// Why nobody is signed in to the Devin CLI, and how to sign in.
const NOT_SIGNED_IN: &str =
    "devin is not signed in: run /login devin, or `rho login devin` in a shell";

/// The last sign-in hint, without waiting for the CLI. Only the list
/// consumes completed probes; a turn always checks for itself.
pub(crate) fn signed_out(devin: &CliExecutable, environment: &Ambient) -> Option<String> {
    static SIGN_INS: Mutex<VecDeque<SignIn>> = Mutex::new(VecDeque::new());
    let key = SignInKey {
        devin: devin.path().to_path_buf(),
        home: environment.read("HOME"),
        xdg_data_home: environment.read("XDG_DATA_HOME"),
    };
    let mut cache = SIGN_INS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(index) = cache.iter().position(|entry| entry.key == key) {
        let mut entry = cache.remove(index)?;
        let hint = entry.refresh(devin, environment);
        cache.push_back(entry);
        return hint;
    }
    // One sign-in normally serves every client of a daemon. Keep room for
    // separate homes, but never queue work or evict a running probe.
    const MAX_SIGN_INS: usize = 4;
    if cache.len() == MAX_SIGN_INS {
        let Some(oldest) = cache.iter().position(|entry| !entry.running()) else {
            tracing::warn!(
                limit = MAX_SIGN_INS,
                requested = cache.len() + 1,
                "Devin sign-in probe limit reached"
            );
            return None;
        };
        cache.remove(oldest);
    }
    cache.push_back(SignIn::start(key, devin, environment));
    None
}

/// Devin CLI 3000.16.16 looks under `$XDG_DATA_HOME/devin`, falling back
/// to `$HOME/.local/share/devin`. Never retain the client's full environment.
#[derive(PartialEq, Eq)]
struct SignInKey {
    devin: PathBuf,
    home: Option<String>,
    xdg_data_home: Option<String>,
}

struct SignIn {
    key: SignInKey,
    started: Instant,
    probe: Option<JoinHandle<bool>>,
    signed_out_at: Option<Instant>,
}

impl SignIn {
    fn start(key: SignInKey, devin: &CliExecutable, environment: &Ambient) -> Self {
        Self {
            key,
            started: Instant::now(),
            probe: Some(Self::probe(devin, environment)),
            signed_out_at: None,
        }
    }

    fn probe(devin: &CliExecutable, environment: &Ambient) -> JoinHandle<bool> {
        let (devin, environment) = (devin.clone(), environment.clone());
        tokio::spawn(async move { matches!(signed_in(&devin, &environment).await, Ok(false)) })
    }

    fn running(&self) -> bool {
        self.probe
            .as_ref()
            .is_some_and(|probe| !probe.is_finished())
    }

    fn refresh(&mut self, devin: &CliExecutable, environment: &Ambient) -> Option<String> {
        if let Some(result) = self.probe.as_mut().and_then(FutureExt::now_or_never) {
            self.signed_out_at = matches!(result, Ok(true)).then_some(self.started);
            self.probe = None;
        }
        // Space starts by at least one warm CLI round trip (up to 0.89 s,
        // see `refusal`). Refreshing must not extend an old hint's lifetime.
        if self.probe.is_none() && self.started.elapsed() >= Duration::from_secs(1) {
            self.started = Instant::now();
            self.probe = Some(Self::probe(devin, environment));
        }
        self.signed_out_at
            .filter(|at| at.elapsed() < PROBE_TIMEOUT)
            .map(|_| NOT_SIGNED_IN.to_owned())
    }
}

/// `rho login devin`: hand this terminal to `devin auth login` in `flow`.
pub(crate) async fn login(flow: LoginFlow) -> anyhow::Result<()> {
    let devin = executable::resolve(&Ambient::ThisProcess)?;
    let status = devin
        .try_command(flow.args().iter().copied())?
        .status()
        .await?;
    anyhow::ensure!(
        status.success(),
        "could not sign in to devin: `{}` exited with {status}",
        flow.command_line()
    );
    Ok(())
}

/// Whether `devin auth status`, run in `environment`, says someone is
/// signed in.
async fn signed_in(devin: &CliExecutable, environment: &Ambient) -> Result<bool, DevinProbeError> {
    let status =
        run_bounded_probe_in(devin, &["auth", "status"], PROBE_TIMEOUT, environment).await?;
    let line = match first_line(&status.stdout) {
        line if line.is_empty() => first_line(&status.stderr),
        line => line,
    };
    match classify_auth_status(&line) {
        AuthStatus::SignedIn => Ok(true),
        AuthStatus::SignedOut => Ok(false),
        AuthStatus::Unknown if !status.status.success() => Err(DevinProbeError::ExitStatus {
            command: "auth status",
            status: status.status,
            first_line: line,
        }),
        AuthStatus::Unknown => Err(DevinProbeError::UnknownAuthStatus { first_line: line }),
    }
}

/// `devin --version`, as "3000.16.16 (37875ab7ce1e)": without the program
/// name it starts with.
async fn version(devin: &CliExecutable) -> Result<String, DevinProbeError> {
    let output = run_bounded_probe(devin, &["--version"], PROBE_TIMEOUT).await?;
    if !output.status.success() {
        return Err(DevinProbeError::ExitStatus {
            command: "--version",
            status: output.status,
            first_line: first_line(&output.stderr),
        });
    }
    let line = first_line(&output.stdout);
    Ok(line
        .strip_prefix(DEVIN_PROGRAM)
        .map_or(line.as_str(), str::trim_start)
        .to_owned())
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
