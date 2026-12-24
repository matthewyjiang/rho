//! The one door to the forges: [`Readers`], which gives each host's reads a
//! [`Reader`] in turn.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use tokio::sync::OwnedMutexGuard;

use super::{
    gh::ReadError,
    model::{Batch, Budget, FetchPlan},
    poller::{Budgets, BUDGET_FLOOR, DEAREST_MEASURED_COST},
    registry::ForgeRegistry,
};

/// Each host's turns to read. Two reads of one host never overlap, and a
/// host that hangs holds up only its own.
pub(super) struct Readers {
    forges: Arc<ForgeRegistry>,
    /// Shared with the service, which reads it for clients.
    budgets: Arc<Budgets>,
    turns: Mutex<HashMap<String, Turns>>,
}

/// One host's turns.
#[derive(Clone, Default)]
struct Turns {
    /// Held by the [`Reader`] whose turn it is.
    read: Arc<tokio::sync::Mutex<()>>,
    /// Held by the one tick that waits for `read`.
    tick: Arc<tokio::sync::Mutex<()>>,
}

impl Readers {
    pub(super) fn new(forges: Arc<ForgeRegistry>, budgets: Arc<Budgets>) -> Self {
        Self {
            forges,
            budgets,
            turns: Mutex::default(),
        }
    }

    /// `host`'s reader, once every read of it asked for before is done.
    pub(super) async fn turn(&self, host: &str) -> Reader {
        let read = self.turns(host).read;
        Reader {
            forges: Arc::clone(&self.forges),
            budgets: Arc::clone(&self.budgets),
            host: host.to_owned(),
            _turn: read.lock_owned().await,
        }
    }

    /// [`Self::turn`] for a tick; `None` when another tick waits for one
    /// already, which will read all that is due then. So ticks of a host
    /// that hangs do not pile up.
    pub(super) async fn tick_turn(&self, host: &str) -> Option<Reader> {
        let _waiting = self.turns(host).tick.try_lock_owned().ok()?;
        Some(self.turn(host).await)
    }

    fn turns(&self, host: &str) -> Turns {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        turns.entry(host.to_owned()).or_default().clone()
    }
}

/// The only way to one host's forge: holding it is having the host's turn
/// ([`Readers`]), and each read passes the host's budget guard.
pub(super) struct Reader {
    forges: Arc<ForgeRegistry>,
    budgets: Arc<Budgets>,
    host: String,
    _turn: OwnedMutexGuard<()>,
}

impl Reader {
    pub(super) fn host(&self) -> &str {
        &self.host
    }

    /// The host's budget while reads of it wait; see [`Budgets::paused`].
    pub(super) fn paused(&self, now: u64) -> Option<Budget> {
        self.budgets.paused(&self.host, now)
    }

    /// Asks the host what `plan` asks, through the forge that serves it now,
    /// and keeps the budget it answers with. Callers check [`Self::paused`]
    /// first.
    pub(super) async fn read(&mut self, plan: &FetchPlan) -> Result<Batch, ReadError> {
        let host = &self.host;
        let forge = self.forges.reading(host).await?;
        let read = forge.read(host, plan).await;
        if let Ok(Batch {
            budget: Some(budget),
            ..
        }) = &read
        {
            self.keep_budget(budget);
        }
        read
    }

    /// Whether the host has an adapter that goes by branch, so a checkout kept
    /// with its commit must drop it ([`Checkout::go_by_branch`]). An adapter
    /// that hasn't said yet, or not lately, is asked `describe` now, in the
    /// host's turn, so one that hangs holds up only its own host.
    ///
    /// [`Checkout::go_by_branch`]: super::checkout::Checkout::go_by_branch
    pub(super) async fn goes_by_branch(&self) -> Result<bool, ReadError> {
        let Some(adapter) = self.forges.adapter(&self.host).await else {
            return Ok(false);
        };
        let by_commit = adapter.learn_goes_by_commit().await;
        by_commit.map(|goes| !goes).map_err(ReadError::Adapter)
    }

    fn keep_budget(&self, budget: &Budget) {
        let host = &self.host;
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
