//! The daemon's side of `rho/runtime/install`: installing the program a
//! runtime's sessions run, for a person's frontend. Today only Claude Code's
//! adapter ([`rho_other_agents::claude_runtime::install`]).
//! Only one runs at a time; a call meanwhile joins it
//! ([`super::installs::Installs`]). A daemon's stop kills npm.

use std::path::{Path, PathBuf};

use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::CancellationToken;

use super::{installs::Installs, machine::failed};
use rho_daemon_link::daemon::Shutdown;
use rho_other_agents::{
    agent_runtime::AgentRuntime,
    ambient::Ambient,
    claude_runtime::{
        executable::INSTALL_COMMAND,
        install::{install, InstallError},
    },
};

/// How an install ended: why it failed is for the client only, as it may
/// quote npm.
type Outcome = Result<(), String>;

/// The installs of runtimes' programs on the daemon's machine.
pub(super) struct RuntimeInstalls {
    rho_home: PathBuf,
    /// Of Claude Code's adapter, the one program it installs.
    claude: Installs<(), Outcome>,
}

/// The login's environment npm runs in.
pub(super) struct LoginEnvironment {
    pub(super) variables: Ambient,
    /// What a person does when it has no npm.
    pub(super) without_npm: &'static str,
}

/// What a person runs to install the program of `runtime`, where
/// `rho/runtime/install` can too: `rho/runtime/list` offers exactly those.
pub(super) fn install_command(runtime: AgentRuntime) -> Option<&'static str> {
    match runtime {
        AgentRuntime::ClaudeCli => Some(INSTALL_COMMAND),
        AgentRuntime::Rho
        | AgentRuntime::Antigravity
        | AgentRuntime::Devin
        | AgentRuntime::Kiro => None,
    }
}

impl RuntimeInstalls {
    pub(super) fn new(rho_home: &Path, shutdown: &Shutdown) -> Self {
        Self {
            rho_home: rho_home.to_owned(),
            claude: Installs::new(shutdown.token().clone()),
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

    /// Installs Claude Code's adapter with the npm of `login`, or joins the
    /// install under way, and answers once it is over.
    pub(super) async fn claude(&self, login: LoginEnvironment) -> Result<(), RpcError> {
        let install = self.claude.start_or_join((), |stop| {
            let rho_home = self.rho_home.clone();
            async move { run(&rho_home, &login, &stop).await }
        })?;
        install
            .outcome()
            .await
            .unwrap_or_else(|| Err("the install stopped unexpectedly".to_owned()))
            .map_err(|why| failed(format!("could not install Claude Code's adapter: {why}")))
    }

    /// How many installs run now.
    pub(super) fn under_way(&self) -> usize {
        self.claude.under_way()
    }

    /// Resolves once no install runs, for a daemon whose stop was requested.
    pub(super) async fn stopped(&self) {
        self.claude.stopped().await;
    }
}

/// Runs one install to its end, which `stop` cuts short, and logs how it
/// ended, never what npm printed.
async fn run(rho_home: &Path, login: &LoginEnvironment, stop: &CancellationToken) -> Outcome {
    tracing::info!(target: "rho_coding_agent::app::daemon_host::runtime_installs", "installing Claude Code's adapter");
    let error = match install(rho_home, &login.variables, stop).await {
        Ok(()) => {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::runtime_installs", "Claude Code's adapter is installed");
            return Ok(());
        }
        Err(error) => error,
    };
    tracing::warn!(target: "rho_coding_agent::app::daemon_host::runtime_installs", %error, "could not install Claude Code's adapter");
    Err(match (&error, error.output()) {
        (InstallError::NpmMissing, _) => login.without_npm.to_owned(),
        (_, Some(output)) => format!("{error}\nthe end of its output:\n{output}"),
        (_, None) => error.to_string(),
    })
}

#[cfg(all(test, unix))]
#[path = "runtime_installs_tests.rs"]
mod tests;
