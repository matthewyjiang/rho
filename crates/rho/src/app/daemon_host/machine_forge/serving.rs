//! What serves a pull request's host, and the `gh` a call runs there: what
//! `rho/forge/act` and `rho/forge/diff` ask before they do their work.

use std::path::PathBuf;

use rho_protocol::{ClientEnvironment, RpcError};

use super::{failed, gh_command, status::find, Machine, Origin};
use crate::{
    app::pull_requests::{holds_sign_in, no_forge, Runs},
    config::ForgeProgram,
};

/// The login a call runs programs with.
pub(super) struct Login {
    pub(super) environment: ClientEnvironment,
    origin: Origin,
}

impl Login {
    pub(super) async fn of(machine: &Machine) -> Self {
        let (environment, origin) = machine.login_environment_and_origin().await;
        Self {
            environment,
            origin,
        }
    }

    /// What the forge that serves `host`, in lowercase, runs. Fails when
    /// none does.
    pub(super) async fn serving(&self, machine: &Machine, host: &str) -> Result<Runs, RpcError> {
        let signed_in = || async {
            let gh = self.locate(ForgeProgram::gh(), host).await?;
            let held = holds_sign_in(gh_command(&gh, &self.environment), host).await;
            held.map_err(|error| failed(error.to_string()))
        };
        let served = machine.forges().serving(host, signed_in).await?;
        Ok(served.ok_or_else(|| failed(no_forge(host)))?.runs)
    }

    /// Where `program`, a `gh` to run for `host`, is.
    pub(super) async fn locate(
        &self,
        program: ForgeProgram,
        host: &str,
    ) -> Result<PathBuf, RpcError> {
        let shown = program.to_string();
        let found = find(program, &self.environment, self.origin).await?;
        found.map(|(gh, _)| gh).ok_or_else(|| {
            failed(format!(
                "There's no {shown} on this machine to run for {host}."
            ))
        })
    }
}
