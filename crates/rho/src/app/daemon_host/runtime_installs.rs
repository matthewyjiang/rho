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
use tokio::{sync::watch, task::JoinHandle};

use super::machine::failed;
use crate::{claude_runtime::install::install, daemon::Shutdown, session_environment::Ambient};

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
    claude: Mutex<Option<Running>>,
}

struct Running {
    task: JoinHandle<()>,
    /// `Some` once the install is over.
    over: watch::Receiver<Option<Outcome>>,
}

impl Running {
    fn is_over(&self) -> bool {
        // A task that panicked ended without saying.
        self.task.is_finished() || self.over.borrow().is_some()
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

    /// Whether this daemon can install the program of `runtime`, or the
    /// refusal of a call that asks it to.
    pub(super) fn check(runtime: wire::AgentRuntime) -> Result<(), RpcError> {
        match runtime {
            wire::AgentRuntime::ClaudeCli => Ok(()),
            // `AgentRuntime` is non-exhaustive.
            _ => Err(RpcError::new(
                ErrorCode::InvalidParams,
                "this daemon can only install the program of the runtime `claude-cli`",
            )),
        }
    }

    /// Installs Claude Code's adapter with the npm of the login
    /// `environment`, or joins the install under way, and answers once it is
    /// over.
    pub(super) async fn claude(&self, environment: Ambient) -> Result<(), RpcError> {
        let mut over = self.start_or_join(environment)?;
        let outcome = match over.wait_for(Option::is_some).await {
            Ok(outcome) => outcome.clone().expect("waited until it is over"),
            // The task panicked.
            Err(_) => Err("the install stopped unexpectedly".to_owned()),
        };
        outcome.map_err(|why| failed(format!("could not install Claude Code's adapter: {why}")))
    }

    fn start_or_join(
        &self,
        environment: Ambient,
    ) -> Result<watch::Receiver<Option<Outcome>>, RpcError> {
        let mut claude = self.lock();
        // Under the lock, so none starts once `stopped` looked.
        if self.shutdown.is_requested() {
            return Err(failed(
                "the daemon is stopping, so it installs nothing; ask again once it runs",
            ));
        }
        if let Some(running) = claude.as_ref().filter(|running| !running.is_over()) {
            return Ok(running.over.clone());
        }
        let (finished, over) = watch::channel(None);
        let task = tokio::spawn({
            let (rho_home, shutdown) = (self.rho_home.clone(), self.shutdown.clone());
            async move {
                let outcome = run(&rho_home, &environment, &shutdown).await;
                finished.send_replace(Some(outcome));
            }
        });
        *claude = Some(Running {
            task,
            over: over.clone(),
        });
        Ok(over)
    }

    /// How many installs run now.
    pub(super) fn under_way(&self) -> usize {
        usize::from(
            self.lock()
                .as_ref()
                .is_some_and(|running| !running.is_over()),
        )
    }

    /// Resolves once no install runs, for a daemon whose stop was requested.
    pub(super) async fn stopped(&self) {
        let running = self.lock().take();
        if let Some(running) = running {
            // One that panicked is over too.
            let _ = running.task.await;
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Running>> {
        // Replaced whole, so a panic leaves nothing half-made.
        self.claude.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs one install to its end, which `shutdown` cuts short, and logs how it
/// ended, never what npm printed.
async fn run(rho_home: &Path, environment: &Ambient, shutdown: &Shutdown) -> Outcome {
    tracing::info!("installing Claude Code's adapter");
    let stop = CancellationToken::new();
    let mut installing = std::pin::pin!(install(rho_home, environment, &stop));
    let done = tokio::select! {
        done = &mut installing => done,
        () = shutdown.requested() => {
            stop.cancel();
            installing.await
        }
    };
    match done {
        Ok(()) => {
            tracing::info!("Claude Code's adapter is installed");
            Ok(())
        }
        Err(error) => {
            tracing::warn!(%error, "could not install Claude Code's adapter");
            Err(match error.output() {
                Some(output) => format!("{error}\nthe end of its output:\n{output}"),
                None => error.to_string(),
            })
        }
    }
}

#[cfg(all(test, unix))]
#[path = "runtime_installs_tests.rs"]
mod tests;
