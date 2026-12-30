//! Host selection and provider implementations for the daemon's forge calls.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use futures_util::future::BoxFuture;
use rho_protocol::{
    methods::{
        ForgePullRequestAction, ForgeSource, ListedForge, PullRequestArtifact, PullRequestId,
        FORGE_DEADLINE_SECS,
    },
    ClientEnvironment, ErrorCode, RpcError,
};

use super::{
    adapter::ExternalForge, holds_sign_in, no_forge, quiet_gh, Changes, Forge, ForgeListing,
    ForgeLogin, ForgeRegistry, GhCli, MachineForge, PrId,
};
use crate::config::ForgeProgram;
use rho_other_agents::client_variables;
use tokio::process::Command;

pub(crate) mod act;
mod artifacts;
mod github;
mod list;
mod listed;
pub(crate) mod status;

impl ForgeLogin {
    /// What the forge that serves `host`, in lowercase, runs. Fails when
    /// none does.
    pub(crate) async fn serving(
        &self,
        registry: &ForgeRegistry,
        host: &str,
    ) -> Result<Arc<dyn Forge>, RpcError> {
        let signed_in = || async {
            let gh = self.locate(ForgeProgram::gh(), host).await?;
            let held = holds_sign_in(gh_command(&gh, &self.environment), host).await;
            held.map_err(|error| RpcError::new(ErrorCode::HostCallFailed, error.to_string()))
        };
        let served = registry.serving(host, signed_in).await?;
        Ok(served
            .ok_or_else(|| RpcError::new(ErrorCode::HostCallFailed, no_forge(host)))?
            .forge)
    }

    /// Where `program`, a `gh` to run for `host`, is.
    async fn locate(&self, program: ForgeProgram, host: &str) -> Result<PathBuf, RpcError> {
        let shown = program.to_string();
        let found = status::find(program, &self.environment, self.origin).await?;
        found.map(|(gh, _)| gh).ok_or_else(|| {
            RpcError::new(
                ErrorCode::HostCallFailed,
                format!("There's no {shown} on this machine to run for {host}."),
            )
        })
    }
}

impl MachineForge for GhCli {
    fn act<'a>(
        &'a self,
        login: &'a ForgeLogin,
        pr: &'a PullRequestId,
        action: ForgePullRequestAction,
        _seen: Option<String>,
    ) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            if matches!(action, ForgePullRequestAction::Custom { .. }) {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("The forge for {} offers no custom actions.", pr.host),
                ));
            }
            let command = act::pr(action)?;
            let gh = login.locate(self.program.clone(), &pr.host).await?;
            act::run(&gh, &login.environment, pr, command).await
        })
    }

    fn diff<'a>(
        &'a self,
        login: &'a ForgeLogin,
        pr: &'a PullRequestId,
        limit: u64,
    ) -> BoxFuture<'a, Result<Option<Changes>, RpcError>> {
        Box::pin(async move {
            let gh = login.locate(self.program.clone(), &pr.host).await?;
            github::read(&gh, &login.environment, pr, limit)
                .await
                .map(Some)
        })
    }

    fn artifacts<'a>(
        &'a self,
        login: &'a ForgeLogin,
        pr: &'a PullRequestId,
    ) -> BoxFuture<'a, Result<Vec<PullRequestArtifact>, RpcError>> {
        Box::pin(async move {
            let gh = login.locate(self.program.clone(), &pr.host).await?;
            artifacts::read(&gh, &login.environment, pr).await
        })
    }

    fn list<'a>(
        &'a self,
        listing: &'a ForgeListing<'_>,
        host: &'a str,
        source: ForgeSource,
    ) -> BoxFuture<'a, ListedForge> {
        Box::pin(async move { listing.github(host, source, self.program.clone()).await })
    }
}

impl MachineForge for ExternalForge {
    fn act<'a>(
        &'a self,
        _login: &'a ForgeLogin,
        pr: &'a PullRequestId,
        action: ForgePullRequestAction,
        seen: Option<String>,
    ) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            self.act(&PrId::from(pr), action, seen)
                .await
                .map_err(|error| RpcError::new(ErrorCode::HostCallFailed, error.message))
        })
    }

    fn diff<'a>(
        &'a self,
        _login: &'a ForgeLogin,
        pr: &'a PullRequestId,
        limit: u64,
    ) -> BoxFuture<'a, Result<Option<Changes>, RpcError>> {
        Box::pin(async move {
            self.diff(&PrId::from(pr), limit)
                .await
                .map_err(|error| RpcError::new(ErrorCode::HostCallFailed, error.message))
        })
    }

    fn list<'a>(
        &'a self,
        listing: &'a ForgeListing<'_>,
        host: &'a str,
        source: ForgeSource,
    ) -> BoxFuture<'a, ListedForge> {
        Box::pin(async move { listing.adapter(host, source, self).await })
    }
}

/// The value of `name` in `environment`, if set, its name matched as the
/// OS matches it ([`client_variables::find`]).
pub(crate) fn var<'a>(environment: &'a ClientEnvironment, name: &str) -> Option<&'a str> {
    client_variables::find(environment.iter(), name)
}

/// `gh` at `program`, to run with only the login's `environment`, quiet,
/// with no input, and killed when dropped ([`quiet_gh`]), by
/// [`rho_host_process::supervised_command::supervised_output`], in a process tree of its own that is killed with
/// all in it once it ends or the call stops waiting, as at its deadline.
pub(crate) fn gh_command(program: &Path, environment: &ClientEnvironment) -> Command {
    let mut command = Command::new(program);
    // Before `quiet_gh`, whose variables `env_clear` would forget.
    command.env_clear().envs(environment.iter());
    quiet_gh(&mut command);
    command
}

/// What a call, or a forge of `rho/forge/list`, past [`FORGE_DEADLINE_SECS`] says.
pub(crate) fn out_of_time() -> RpcError {
    RpcError::new(
        ErrorCode::HostCallFailed,
        format!("The forge didn't answer within {FORGE_DEADLINE_SECS} s (FORGE_DEADLINE_SECS)."),
    )
}
