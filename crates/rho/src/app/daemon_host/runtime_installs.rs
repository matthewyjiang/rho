//! The daemon's side of `rho/runtime/install`: installing the program a
//! runtime's sessions run, for a person's frontend. Today only Claude Code's
//! adapter ([`crate::claude_runtime::install`]).
//!
//! The install runs in a task of the daemon's, so it goes on when the
//! connection that asked closes. Only one runs at a time; a call meanwhile
//! joins it. It counts as work in progress ([`super::work::Work`]), so an
//! upgrade that waits until nothing would be cut short waits for it. A stop,
//! or a restart a person asked for, does not: it kills npm, and the daemon
//! waits for that before it exits or re-executes itself
//! ([`RuntimeInstalls::stopped`]).

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::CancellationToken;
use tokio::sync::watch;

use super::{
    machine::{failed, Origin},
    machine_update::stopping,
};
use crate::{
    agent::AgentRuntime,
    claude_runtime::{
        executable::INSTALL_COMMAND,
        install::{install, InstallError},
    },
    daemon::Shutdown,
    session_environment::Ambient,
};

/// How an install ended: why it failed is for the client only, as it may
/// quote npm.
type Outcome = Result<(), String>;

/// The installs of runtimes' programs on the daemon's machine.
pub(super) struct RuntimeInstalls {
    rho_home: PathBuf,
    /// Requested once the daemon stops: none starts after it, and the one
    /// running ends.
    shutdown: Shutdown,
    /// The last install of Claude Code's adapter, running or over.
    claude: Mutex<Option<Over>>,
}

/// How an install ends: `Some` once it is over.
type Over = watch::Receiver<Option<Outcome>>;

fn is_over(install: &Over) -> bool {
    // One whose task panicked dropped its sender without saying.
    install.has_changed().is_err() || install.borrow().is_some()
}

/// The login's environment npm runs in, and where it came from.
pub(super) struct LoginEnvironment {
    pub(super) variables: Ambient,
    pub(super) origin: Origin,
}

/// What a person runs to install the program of `runtime`, where
/// `rho/runtime/install` can too: `rho/runtime/list` offers exactly those.
pub(super) fn install_command(runtime: AgentRuntime) -> Option<&'static str> {
    match runtime {
        AgentRuntime::ClaudeCli => Some(INSTALL_COMMAND),
        AgentRuntime::Rho | AgentRuntime::Antigravity | AgentRuntime::Devin => None,
    }
}

impl RuntimeInstalls {
    pub(super) fn new(rho_home: &Path, shutdown: Shutdown) -> Self {
        Self {
            rho_home: rho_home.to_owned(),
            shutdown,
            claude: Mutex::default(),
        }
    }

    /// Refuses a call for a `runtime` this daemon cannot install.
    pub(super) fn check(runtime: wire::AgentRuntime) -> Result<(), RpcError> {
        AgentRuntime::try_from(runtime)
            .ok()
            .and_then(install_command)
            .map(drop)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "this daemon can only install the program of the runtime `claude-cli`",
                )
            })
    }

    /// Installs Claude Code's adapter with the npm of `login`, or
    /// joins the install under way, and answers once it is
    /// over.
    pub(super) async fn claude(&self, login: LoginEnvironment) -> Result<(), RpcError> {
        let mut over = self.start_or_join(login)?;
        let outcome = match over.wait_for(Option::is_some).await {
            Ok(outcome) => outcome.clone().expect("waited until it is over"),
            // The task panicked.
            Err(_) => Err("the install stopped unexpectedly".to_owned()),
        };
        outcome.map_err(|why| failed(format!("could not install Claude Code's adapter: {why}")))
    }

    fn start_or_join(&self, login: LoginEnvironment) -> Result<Over, RpcError> {
        let mut claude = self.lock();
        // Under the lock, so none starts once `stopped` looked.
        if self.shutdown.is_requested() {
            return Err(stopping("installs nothing"));
        }
        if let Some(running) = claude.as_ref().filter(|install| !is_over(install)) {
            return Ok(running.clone());
        }
        let (finished, over) = watch::channel(None);
        tokio::spawn({
            let (rho_home, stop) = (self.rho_home.clone(), self.shutdown.token().clone());
            async move {
                let outcome = run(&rho_home, &login, &stop).await;
                finished.send_replace(Some(outcome));
            }
        });
        *claude = Some(over.clone());
        Ok(over)
    }

    /// How many installs run now.
    pub(super) fn under_way(&self) -> usize {
        usize::from(
            self.lock()
                .as_ref()
                .is_some_and(|install| !is_over(install)),
        )
    }

    /// Resolves once no install runs, for a daemon whose stop was requested.
    pub(super) async fn stopped(&self) {
        let running = self.lock().take();
        if let Some(mut over) = running {
            // One that panicked is over too.
            let _ = over.wait_for(Option::is_some).await;
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Over>> {
        // Replaced whole, so a panic leaves nothing half-made.
        self.claude.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs one install to its end, which `stop` cuts short, and logs how it
/// ended, never what npm printed.
async fn run(rho_home: &Path, login: &LoginEnvironment, stop: &CancellationToken) -> Outcome {
    tracing::info!("installing Claude Code's adapter");
    let error = match install(rho_home, &login.variables, stop).await {
        Ok(()) => {
            tracing::info!("Claude Code's adapter is installed");
            return Ok(());
        }
        Err(error) => error,
    };
    tracing::warn!(%error, login = ?login.origin, "could not install Claude Code's adapter");
    Err(match (&error, login.origin) {
        // It may well be installed where only the login's `PATH` says.
        (InstallError::NpmMissing, Origin::Fallback | Origin::Hung) => {
            "npm was not found, and rho could not read the PATH your login sets; install Node.js if it is missing, then restart the rho daemon".to_owned()
        }
        _ => match error.output() {
            Some(output) => format!("{error}\nthe end of its output:\n{output}"),
            None => error.to_string(),
        },
    })
}

#[cfg(all(test, unix))]
#[path = "runtime_installs_tests.rs"]
mod tests;
