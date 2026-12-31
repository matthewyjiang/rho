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
//! The daemon owns the call deadline, response and streams. Pull request
//! providers select and run the forge using the machine login.
//! `fetch` retrieves pictures on the machine.
//! `show` asks the pull request service, whose reads share a host's queue
//! and rate limit, and run `gh` with the daemon's own environment.

use std::{future::Future, time::Duration};

use rho_protocol::{
    methods::{
        ForgeActParams, ForgeActResponse, ForgeArtifactsParams, ForgeArtifactsResponse, ForgeDiff,
        ForgeDiffParams, ForgeFetchParams, ForgeFetchResponse, ForgeListParams, ForgeListResponse,
        ForgePullRequestActParams, ForgePullRequestActResponse, ForgeShowParams, ForgeStatusParams,
        GhStatus, PullRequestDetail, FORGE_DEADLINE_SECS,
    },
    Caller, ForgeService, RpcError,
};

use super::machine::{absolute, failed, host_path, log_call, spawn_stream, Machine};
use rho_host_process::supervised_command::supervised_output;
use rho_host_process::user_login::Origin;
use rho_pull_requests::{
    provider::{gh_command, out_of_time, var},
    ForgeLogin,
};

mod act;
mod artifacts;
mod diff;
mod fetch;
mod list;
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

async fn login(machine: &Machine) -> ForgeLogin {
    let (environment, origin) = machine.login_environment_and_origin().await;
    ForgeLogin {
        environment,
        origin,
    }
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
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::machine_forge",
                deadline_secs = FORGE_DEADLINE_SECS,
                "a forge call didn't end in time"
            );
            Err(out_of_time())
        }
    }
}

#[cfg(all(test, unix))]
#[path = "machine_forge_tests.rs"]
mod tests;
