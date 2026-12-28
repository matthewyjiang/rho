//! Host selection and provider implementations for the daemon's forge calls.

use std::{path::PathBuf, sync::Arc};

use futures_util::future::BoxFuture;
use rho_protocol::{
    methods::{
        ForgePullRequestAction, ForgeSource, ListedForge, PullRequestArtifact, PullRequestId,
    },
    ErrorCode, RpcError,
};

use super::{act, artifacts, diff, failed, gh_command, status::find, Machine};
pub(super) use crate::app::pull_requests::ForgeLogin as Login;
use crate::{
    app::pull_requests::{
        adapter::ExternalForge, holds_sign_in, no_forge, Changes, Forge, ForgeListing, GhCli,
        MachineForge, PrId,
    },
    config::ForgeProgram,
};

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
    pub(super) async fn serving(
        &self,
        machine: &Machine,
        host: &str,
    ) -> Result<Arc<dyn Forge>, RpcError> {
        let signed_in = || async {
            let gh = self.locate(ForgeProgram::gh(), host).await?;
            let held = holds_sign_in(gh_command(&gh, &self.environment), host).await;
            held.map_err(|error| failed(error.to_string()))
        };
        let served = machine.forges().serving(host, signed_in).await?;
        Ok(served.ok_or_else(|| failed(no_forge(host)))?.forge)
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

impl MachineForge for GhCli {
    fn act<'a>(
        &'a self,
        login: &'a Login,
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
        login: &'a Login,
        pr: &'a PullRequestId,
        limit: u64,
    ) -> BoxFuture<'a, Result<Option<Changes>, RpcError>> {
        Box::pin(async move {
            let gh = login.locate(self.program.clone(), &pr.host).await?;
            diff::github::read(&gh, &login.environment, pr, limit)
                .await
                .map(Some)
        })
    }

    fn artifacts<'a>(
        &'a self,
        login: &'a Login,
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
        _login: &'a Login,
        pr: &'a PullRequestId,
        action: ForgePullRequestAction,
        seen: Option<String>,
    ) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            self.act(&PrId::from(pr), action, seen)
                .await
                .map_err(|error| failed(error.message))
        })
    }

    fn diff<'a>(
        &'a self,
        _login: &'a Login,
        pr: &'a PullRequestId,
        limit: u64,
    ) -> BoxFuture<'a, Result<Option<Changes>, RpcError>> {
        Box::pin(async move {
            self.diff(&PrId::from(pr), limit)
                .await
                .map_err(|error| failed(error.message))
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
