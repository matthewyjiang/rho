//! Operations on the forge selected for a host.
use std::sync::Arc;

use futures_util::future::BoxFuture;
use rho_protocol::{
    methods::{
        ForgePullRequestAction, ForgeSource, ListedForge, PullRequestArtifact, PullRequestId,
    },
    ClientEnvironment, RpcError,
};
use tokio::time::Instant;

use super::{
    adapter::ExternalForge,
    gh::ReadError,
    model::{Batch, FetchPlan, PrId, RepoId},
    target::Named,
    Changes,
};
use rho_host_process::user_login::Origin;

/// One provider for a host's poller reads and machine operations. Reads can
/// return partial answers in the batch; only a wholly unanswered query fails.
pub(crate) trait Forge: MachineForge + Send + Sync {
    /// Parse an absolute URL or a shorthand in `origin`, without sending credentials.
    /// GitHub's qualified shorthand always names github.com, even on Enterprise.
    fn reference(&self, text: &str, origin: Option<&RepoId>) -> Result<Named, &'static str> {
        let pr = PrId::parse(text, None).or_else(|_| PrId::parse(text, origin))?;
        Ok(Named { url: pr.url(), pr })
    }

    /// Interpret the path of an origin already matched to this provider's host.
    fn repository(&self, url: &str) -> Option<RepoId> {
        RepoId::from_url(url)
    }

    /// Adapter-only extensions for link resolution and checkout discovery.
    fn adapter(self: Arc<Self>) -> Option<Arc<ExternalForge>> {
        None
    }

    /// `plan` as the reads to make of it, each within what this provider can
    /// answer in one. Nothing is dropped.
    fn split(&self, plan: FetchPlan) -> Vec<FetchPlan>;

    /// Asks `host`, such as `github.com`, what `plan` asks.
    fn read<'a>(
        &'a self,
        host: &'a str,
        plan: &'a FetchPlan,
    ) -> BoxFuture<'a, Result<Batch, ReadError>>;

    /// Whether it holds a sign-in for `host`, without asking the host:
    /// what lets it serve a host with no entry of its own (see
    /// [`super::registry::ForgeRegistry::serving`]). An error when it
    /// couldn't tell.
    fn signed_in<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<bool, ReadError>>;
}

/// What every forge of one call is asked with.
pub(crate) struct ForgeListing<'a> {
    pub(crate) environment: &'a ClientEnvironment,
    pub(crate) origin: Origin,
    pub(crate) deadline: Instant,
}

/// The machine login captured once for a request, including host discovery.
pub(crate) struct ForgeLogin {
    pub(crate) environment: ClientEnvironment,
    pub(crate) origin: Origin,
}

/// Provider operations for the daemon. The caller owns the RPC deadline and
/// streams the resulting patch. A provider without diffs returns `Ok(None)`.
pub(crate) trait MachineForge {
    fn act<'a>(
        &'a self,
        login: &'a ForgeLogin,
        pr: &'a PullRequestId,
        action: ForgePullRequestAction,
        seen: Option<String>,
    ) -> BoxFuture<'a, Result<(), RpcError>>;

    fn diff<'a>(
        &'a self,
        login: &'a ForgeLogin,
        pr: &'a PullRequestId,
        limit: u64,
    ) -> BoxFuture<'a, Result<Option<Changes>, RpcError>>;

    /// The artifacts of `pr`: none, for a provider without them.
    fn artifacts<'a>(
        &'a self,
        _login: &'a ForgeLogin,
        _pr: &'a PullRequestId,
    ) -> BoxFuture<'a, Result<Vec<PullRequestArtifact>, RpcError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn list<'a>(
        &'a self,
        listing: &'a ForgeListing<'_>,
        host: &'a str,
        source: ForgeSource,
    ) -> BoxFuture<'a, ListedForge>;
}

#[cfg(test)]
impl MachineForge for super::ScriptedForge {
    fn act<'a>(
        &'a self,
        _login: &'a ForgeLogin,
        _pr: &'a PullRequestId,
        _action: ForgePullRequestAction,
        _seen: Option<String>,
    ) -> BoxFuture<'a, Result<(), RpcError>> {
        unreachable!("the scripted poller only reads")
    }
    fn diff<'a>(
        &'a self,
        _login: &'a ForgeLogin,
        _pr: &'a PullRequestId,
        _limit: u64,
    ) -> BoxFuture<'a, Result<Option<Changes>, RpcError>> {
        unreachable!("the scripted poller only reads")
    }
    fn list<'a>(
        &'a self,
        _listing: &'a ForgeListing<'_>,
        _host: &'a str,
        _source: ForgeSource,
    ) -> BoxFuture<'a, ListedForge> {
        unreachable!("the scripted poller only reads")
    }
}
