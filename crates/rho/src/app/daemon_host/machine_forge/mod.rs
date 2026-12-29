//! The `rho/forge/*` host calls on the daemon's machine (`docs/protocol.md`,
//! "Source control forges"): listing its forges, acting on a pull request,
//! reading one, what it changes and its artifacts, and fetching a forge's
//! pictures, and the earlier check of `gh` alone.
//! Which forge serves a host is the pull request service's to say
//! (`ForgeRegistry`). Each call runs `gh` with the login environment, never
//! letting it prompt, or the host's adapter (`pull_requests::adapter`), within [`FORGE_DEADLINE_SECS`] in all, and is logged
//! with the pull request it names, or the scheme, host and path of a URL:
//! never a URL's query, a comment's text, a patch or a token.
//!
//! This module answers the calls and keeps how `gh` runs; `list`, `status`,
//! `act`, `diff`, `artifacts` and `fetch` do the work, and `serving` finds
//! what serves a pull request's host for `act`, `diff` and `artifacts`.
//! `show` asks the pull request service, whose reads share a host's queue
//! and rate limit, and run `gh` with the daemon's own environment.

use std::{future::Future, path::Path, time::Duration};

use rho_protocol::{
    methods::{
        ForgeActParams, ForgeActResponse, ForgeArtifactsParams, ForgeArtifactsResponse, ForgeDiff,
        ForgeDiffParams, ForgeFetchParams, ForgeFetchResponse, ForgeListParams, ForgeListResponse,
        ForgePullRequestActParams, ForgePullRequestActResponse, ForgeShowParams, ForgeStatusParams,
        GhStatus, PullRequestDetail, FORGE_DEADLINE_SECS,
    },
    Caller, ClientEnvironment, ForgeService, RpcError,
};
use tokio::process::Command;

use super::machine::{
    absolute, blocking, failed, host_path, log_call, spawn_stream, Machine, Origin,
    LOGIN_SHELL_DEADLINE,
};
use crate::app::pull_requests::quiet_gh;
use crate::supervised_command::{supervised_output, supervised_output_with_input};
use rho_other_agents::client_variables;

mod act;
mod artifacts;
mod diff;
mod fetch;
mod list;
mod serving;
mod show;
mod status;

pub(super) use fetch::Web;

/// [`FORGE_DEADLINE_SECS`], which each forge call has in all.
const FORGE_DEADLINE: Duration = Duration::from_secs(FORGE_DEADLINE_SECS);

impl ForgeService for Machine {
    /// Answered in `list.rs`.
    async fn list(
        &self,
        caller: Caller,
        params: ForgeListParams,
    ) -> Result<ForgeListResponse, RpcError> {
        list::list(self, caller, params).await
    }

    /// Answered in `act.rs`.
    async fn act_by_host(
        &self,
        caller: Caller,
        params: ForgeActParams,
    ) -> Result<ForgeActResponse, RpcError> {
        act::act_by_host(self, caller, params).await
    }

    /// Answered in `diff.rs`.
    async fn diff(&self, caller: Caller, params: ForgeDiffParams) -> Result<ForgeDiff, RpcError> {
        diff::diff(self, caller, params).await
    }

    /// Answered in `artifacts.rs`.
    async fn artifacts(
        &self,
        caller: Caller,
        params: ForgeArtifactsParams,
    ) -> Result<ForgeArtifactsResponse, RpcError> {
        artifacts::artifacts(self, caller, params).await
    }

    /// Answered in `show.rs`.
    async fn show(
        &self,
        caller: Caller,
        params: ForgeShowParams,
    ) -> Result<PullRequestDetail, RpcError> {
        show::show(self, caller, params).await
    }

    /// Answered in `status.rs`.
    async fn status(
        &self,
        caller: Caller,
        params: ForgeStatusParams,
    ) -> Result<GhStatus, RpcError> {
        status::status(self, caller, params).await
    }

    /// Answered in `act.rs`.
    async fn act(
        &self,
        caller: Caller,
        params: ForgePullRequestActParams,
    ) -> Result<ForgePullRequestActResponse, RpcError> {
        act::act(self, caller, params).await
    }

    /// Answered in `fetch.rs`.
    async fn fetch(
        &self,
        caller: Caller,
        params: ForgeFetchParams,
    ) -> Result<ForgeFetchResponse, RpcError> {
        fetch::fetch(self, caller, params, self.forge_web()).await
    }
}

/// The value of `name` in `environment`, if set, its name matched as the
/// OS matches it ([`client_variables::find`]).
fn var<'a>(environment: &'a ClientEnvironment, name: &str) -> Option<&'a str> {
    client_variables::find(environment.iter(), name)
}

/// `gh` at `program`, to run with only the login's `environment`, quiet,
/// with no input, and killed when dropped ([`quiet_gh`]), by
/// [`supervised_output`], in a process tree of its own that is killed with
/// all in it once it ends or the call stops waiting, as at its deadline.
fn gh_command(program: &Path, environment: &ClientEnvironment) -> Command {
    let mut command = Command::new(program);
    // Before `quiet_gh`, whose variables `env_clear` would forget.
    command.env_clear().envs(environment.iter());
    quiet_gh(&mut command);
    command
}

/// Runs `call`, all of a forge call, within [`FORGE_DEADLINE`]: past it, the
/// call fails saying so, and the program it runs is killed. A read `show`
/// asked of the pull request service may go on, as others may wait for it.
async fn within_deadline<T>(
    call: impl Future<Output = Result<T, RpcError>>,
) -> Result<T, RpcError> {
    match tokio::time::timeout(FORGE_DEADLINE, call).await {
        Ok(answer) => answer,
        Err(_) => {
            tracing::warn!(
                deadline_secs = FORGE_DEADLINE_SECS,
                "a forge call didn't end in time"
            );
            Err(out_of_time())
        }
    }
}

/// What a call, or a forge of `rho/forge/list`, past [`FORGE_DEADLINE`] says.
fn out_of_time() -> RpcError {
    failed(format!(
        "The forge didn't answer within {FORGE_DEADLINE_SECS} s (FORGE_DEADLINE_SECS)."
    ))
}

#[cfg(all(test, unix))]
#[path = "machine_forge_tests.rs"]
mod tests;
