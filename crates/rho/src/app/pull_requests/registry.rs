//! Which forge serves a host: [`ForgeRegistry`], the daemon's one answer,
//! and [`Reader`], the one door to those forges.

use std::{collections::BTreeMap, sync::Arc};

use super::{
    gh::{Forge, GhCli, ReadError},
    model::{Batch, Budget, FetchPlan, GITHUB},
    poller::{Budgets, BUDGET_FLOOR, DEAREST_MEASURED_COST},
};

/// The forge each host's pull requests are read through. Its keys are
/// hosts in lowercase, as [`super::model::RepoId`] holds them.
///
/// A host with an entry is trusted: a pull request on it may be named from
/// any workspace, and a branch whose `origin` is on it is looked up. Only
/// the daemon adds entries, never an agent or a client, because a forge
/// sends the host it reads the user's sign-in for it.
pub(crate) struct ForgeRegistry {
    by_host: BTreeMap<String, Arc<dyn Forge>>,
    /// Reads the hosts without an entry; see [`Self::forge_for`].
    gh: Arc<dyn Forge>,
}

impl ForgeRegistry {
    /// The daemon's registry: the built-in entry alone, over
    /// [`GhCli::for_daemon`].
    pub(crate) fn for_daemon() -> Self {
        Self::built_in(Arc::new(GhCli::for_daemon()))
    }

    /// The built-in entry alone: `gh` for github.com.
    pub(super) fn built_in(gh: Arc<dyn Forge>) -> Self {
        Self {
            by_host: BTreeMap::from([(GITHUB.to_owned(), Arc::clone(&gh))]),
            gh,
        }
    }

    /// Whether `host` has an entry.
    pub(super) fn serves(&self, host: &str) -> bool {
        self.by_host.contains_key(host)
    }

    /// The hosts with an entry, in order.
    pub(super) fn hosts(&self) -> impl Iterator<Item = &str> {
        self.by_host.keys().map(String::as_str)
    }

    /// The forge that reads the pull requests on `host`: its entry's, or
    /// `gh` when it has none. A pull request on a host without an entry
    /// gets here only once [`super::resolve_pull_request`] found that host
    /// to be the workspace's own `origin`, which the user chose. `gh` can
    /// read it if it is a GitHub Enterprise host the user signed in to.
    /// Private, so only [`Reader`] reaches a forge.
    fn forge_for(&self, host: &str) -> &dyn Forge {
        self.by_host.get(host).unwrap_or(&self.gh).as_ref()
    }

    /// This registry with `forge` serving `host` too.
    #[cfg(test)]
    fn with(mut self, host: &str, forge: Arc<dyn Forge>) -> Self {
        self.by_host.insert(host.to_owned(), forge);
        self
    }
}

/// The only way to the forges. It lives behind the service's async lock, so
/// holding `&mut Reader` is what lets a caller read: reads never overlap,
/// and each passes the host's budget guard.
pub(super) struct Reader {
    forges: Arc<ForgeRegistry>,
    /// Shared with the service, which reads it for clients.
    budgets: Arc<Budgets>,
}

impl Reader {
    pub(super) fn new(forges: Arc<ForgeRegistry>, budgets: Arc<Budgets>) -> Self {
        Self { forges, budgets }
    }

    /// `host`'s budget while reads of it wait; see [`Budgets::paused`].
    pub(super) fn paused(&self, host: &str, now: u64) -> Option<Budget> {
        self.budgets.paused(host, now)
    }

    /// Asks `host` what `plan` asks, through its forge, and keeps the
    /// budget it answers with. Callers check [`Self::paused`] first.
    pub(super) async fn read(&mut self, host: &str, plan: &FetchPlan) -> Result<Batch, ReadError> {
        let read = self.forges.forge_for(host).read(host, plan).await;
        if let Ok(Batch {
            budget: Some(budget),
            ..
        }) = &read
        {
            self.keep_budget(host, budget);
        }
        read
    }

    fn keep_budget(&mut self, host: &str, budget: &Budget) {
        let Budget {
            remaining,
            resets_at,
            cost,
        } = *budget;
        match cost {
            Some(cost) if cost > DEAREST_MEASURED_COST => tracing::warn!(
                host,
                cost,
                remaining,
                dearest_measured = DEAREST_MEASURED_COST,
                "a pull request query cost more rate-limit points than rho measured for its dearest"
            ),
            cost => tracing::debug!(host, ?cost, remaining, "read pull requests"),
        }
        // Nothing reads the host again until the reset, so this is the one
        // warning of the pause.
        if remaining <= BUDGET_FLOOR {
            tracing::warn!(
                host,
                remaining,
                floor = BUDGET_FLOOR,
                resets_at,
                "pausing pull request reads on this host until its rate limit resets"
            );
        }
        self.budgets.keep(host, budget.clone());
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
