//! The one door to the forges: [`Reader`], one host's, which the host's task
//! has ([`super::line`]).

use std::sync::Arc;

use super::{
    forge::Forge,
    gh::ReadError,
    model::{Batch, Budget, FetchPlan},
    poller::{Budgets, BUDGET_FLOOR, DEAREST_MEASURED_COST},
    registry::ForgeRegistry,
};

/// The only way to one host's forge: each read passes the host's budget
/// guard. A host's task makes the only one, so no two reads of it overlap.
pub(super) struct Reader {
    forges: Arc<ForgeRegistry>,
    /// Shared with the service, which reads it for clients.
    budgets: Arc<Budgets>,
    host: String,
}

impl Reader {
    pub(super) fn new(forges: &Arc<ForgeRegistry>, budgets: &Arc<Budgets>, host: &str) -> Self {
        Self {
            forges: Arc::clone(forges),
            budgets: Arc::clone(budgets),
            host: host.to_owned(),
        }
    }

    pub(super) fn host(&self) -> &str {
        &self.host
    }

    /// The host's budget while reads of it wait; see [`Budgets::paused`].
    pub(super) fn paused(&self, now: u64) -> Option<Budget> {
        self.budgets.paused(&self.host, now)
    }

    /// The forge that serves the host now.
    pub(super) async fn forge(&self) -> Result<Arc<dyn Forge>, ReadError> {
        self.forges.reading(&self.host).await
    }

    /// Asks the host what `plan` asks, through its `forge`, and keeps the
    /// budget it answers with. Callers check [`Self::paused`] first.
    pub(super) async fn read(
        &mut self,
        forge: &dyn Forge,
        plan: &FetchPlan,
    ) -> Result<Batch, ReadError> {
        let read = forge.read(&self.host, plan).await;
        if let Ok(Batch {
            budget: Some(budget),
            ..
        }) = &read
        {
            self.keep_budget(budget);
        }
        read
    }

    fn keep_budget(&self, budget: &Budget) {
        let host = &self.host;
        let Budget {
            remaining,
            resets_at,
            cost,
        } = *budget;
        match cost {
            Some(cost) if cost > DEAREST_MEASURED_COST => {
                tracing::warn!(target: "rho_coding_agent::app::pull_requests::reader",
                    host,
                    cost,
                    remaining,
                    dearest_measured = DEAREST_MEASURED_COST,
                    "a pull request query cost more rate-limit points than rho measured for its dearest"
                )
            }
            cost => {
                tracing::debug!(target: "rho_coding_agent::app::pull_requests::reader", host, ?cost, remaining, "read pull requests")
            }
        }
        // Nothing reads the host again until the reset, so this is the one
        // warning of the pause.
        if remaining <= BUDGET_FLOOR {
            tracing::warn!(target: "rho_coding_agent::app::pull_requests::reader",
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
