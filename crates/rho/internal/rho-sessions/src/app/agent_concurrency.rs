//! Live-resizable concurrency pools for delegated agents, granted in the
//! order runs joined them.
//!
//! One global pool (`behavior.agent_concurrency`) covers every delegated run
//! (Rho, Claude, and Antigravity). Claude-cli runs also take a nested
//! Claude permit first (`RHO_CLAUDE_AGENT_CONCURRENCY`) so queued Claude work
//! cannot occupy spare global slots.
//!
//! A run joins its first queue when it is spawned ([`AgentConcurrency::join`]),
//! so runs get capacity in the order they joined each queue, and its
//! [`QueueWatch`] says where it stands while it waits: the budget, that
//! budget's limit, and its position (#1658).

use rho_protocol as wire;
use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
};

use tokio::sync::Notify;

use {crate::config::MAX_AGENT_CONCURRENCY, rho_tools::cancellation::RunCancellation};

use super::agent_binding::CapacityClass;

mod run_slot;

#[cfg(test)]
pub(crate) use run_slot::holding_the_only_slot;
pub(crate) use run_slot::{RunSlot, SlotWait};

/// Default Claude-specific concurrency. Always nested under the total pool so
/// Claude fan-out cannot exceed this even when Rho capacity remains.
const DEFAULT_CLAUDE_CONCURRENCY: NonZeroUsize = NonZeroUsize::new(2).unwrap();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConcurrencyLimits {
    /// `None` for no cap.
    pub total: Option<NonZeroUsize>,
    /// Nested Claude cap before clamping to `total`.
    pub claude_requested: NonZeroUsize,
}

impl ConcurrencyLimits {
    fn claude_nested(self) -> NonZeroUsize {
        match self.total {
            Some(total) => self.claude_requested.min(total),
            None => self.claude_requested,
        }
    }
}

/// A budget delegated runs wait on, named for the setting that sizes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Budget {
    /// Every delegated run: `behavior.agent_concurrency`.
    AgentConcurrency,
    /// Claude-cli runs, nested under the global budget:
    /// `RHO_CLAUDE_AGENT_CONCURRENCY`.
    ClaudeAgentConcurrency,
}

impl Budget {
    /// The setting that sizes the budget, as a user writes it.
    pub fn setting(self) -> &'static str {
        match self {
            Self::AgentConcurrency => "behavior.agent_concurrency",
            Self::ClaudeAgentConcurrency => "RHO_CLAUDE_AGENT_CONCURRENCY",
        }
    }
}

/// Where a waiting run stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuePlace {
    pub budget: Budget,
    pub limit: usize,
    /// 1 for the run that takes the next free slot.
    pub position: usize,
}

/// Shared, live-resizable capacity for delegated runs.
#[derive(Clone)]
pub struct AgentConcurrency {
    total: Arc<Pool>,
    claude: Arc<Pool>,
    claude_requested: NonZeroUsize,
}

pub struct RuntimePermits {
    _total: PoolPermit,
    _claude: Option<PoolPermit>,
}

/// One budget's slots and the runs waiting for one, first come first served.
struct Pool {
    budget: Budget,
    state: Mutex<PoolState>,
}

struct PoolState {
    /// `None` for no cap: every run is granted its slot as it joins, so
    /// none ever waits.
    limit: Option<NonZeroUsize>,
    /// Slots granted and not yet returned. Above `limit` only after the
    /// limit was lowered under work already running.
    active: usize,
    /// Runs waiting, in the order they joined. Never holds a run while a
    /// slot is free: every change that frees one grants it to the front.
    queue: VecDeque<Arc<Waiter>>,
}

/// One run's wait in one pool's queue.
struct Waiter {
    /// Set, under the pool lock, once the pool grants this run a slot.
    granted: AtomicBool,
    notify: Notify,
    /// Where the run joined the queue.
    end: QueueEnd,
}

/// A held slot; dropping it returns the slot to the pool.
struct PoolPermit {
    pool: Arc<Pool>,
}

impl Drop for PoolPermit {
    fn drop(&mut self) {
        let mut state = self.pool.state();
        state.active -= 1;
        state.grant_waiters();
    }
}

impl PoolState {
    /// Grants free slots to the runs at the front of the queue.
    fn grant_waiters(&mut self) {
        while self.limit.is_none_or(|limit| self.active < limit.get()) {
            let Some(waiter) = self.queue.pop_front() else {
                break;
            };
            self.active += 1;
            waiter.granted.store(true, Ordering::Release);
            // Stores the wake when the run is not waiting yet, so a grant
            // between its check and its wait is not lost.
            waiter.notify.notify_one();
        }
    }
}

impl Pool {
    fn new(budget: Budget, limit: Option<NonZeroUsize>) -> Arc<Self> {
        Arc::new(Self {
            budget,
            state: Mutex::new(PoolState {
                limit,
                active: 0,
                queue: VecDeque::new(),
            }),
        })
    }

    fn state(&self) -> MutexGuard<'_, PoolState> {
        // Every update leaves the counts and the queue consistent before it
        // can panic, so a poisoned lock still guards valid state.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn limit(&self) -> Option<NonZeroUsize> {
        self.state().limit
    }

    #[cfg(any(test, feature = "test-support"))]
    fn available(&self) -> usize {
        let state = self.state();
        state
            .limit
            .map_or(usize::MAX, |limit| limit.get().saturating_sub(state.active))
    }

    fn set_limit(&self, limit: Option<NonZeroUsize>) {
        let mut state = self.state();
        state.limit = limit;
        state.grant_waiters();
    }

    /// Joins the back of the queue; a run that finds a free slot and nobody
    /// ahead is granted it at once.
    fn join(self: &Arc<Self>) -> Waiting {
        self.join_at(QueueEnd::Back)
    }

    /// Joins the queue at `end`, granted a free slot at once when nobody is
    /// ahead.
    fn join_at(self: &Arc<Self>, end: QueueEnd) -> Waiting {
        let waiter = Arc::new(Waiter {
            granted: AtomicBool::new(false),
            notify: Notify::new(),
            end,
        });
        let mut state = self.state();
        match end {
            // Behind the runs that joined the front before it, which wait
            // ahead of every run that joined the back.
            QueueEnd::Front => {
                let behind = state
                    .queue
                    .iter()
                    .take_while(|queued| queued.end == QueueEnd::Front)
                    .count();
                state.queue.insert(behind, Arc::clone(&waiter));
            }
            QueueEnd::Back => state.queue.push_back(Arc::clone(&waiter)),
        }
        state.grant_waiters();
        drop(state);
        Waiting {
            pool: Arc::clone(self),
            waiter,
            claimed: false,
        }
    }

    /// Where `waiter` stands, while it is still in the queue.
    fn place(&self, waiter: &Arc<Waiter>) -> Option<QueuePlace> {
        let state = self.state();
        let index = state
            .queue
            .iter()
            .position(|queued| Arc::ptr_eq(queued, waiter))?;
        Some(QueuePlace {
            budget: self.budget,
            // A run waits only on a limit.
            limit: state.limit?.get(),
            position: index + 1,
        })
    }
}

/// Where a run joins a pool's queue. Runs that joined the front wait ahead
/// of those that joined the back; each end is first come, first served.
#[derive(Clone, Copy, PartialEq, Eq)]
enum QueueEnd {
    /// A run that started already and gave its slot back.
    Front,
    Back,
}

/// A run's turn in one pool's queue. Dropped before its slot is claimed, it
/// leaves the queue, or hands a slot granted meanwhile to the next run.
struct Waiting {
    pool: Arc<Pool>,
    waiter: Arc<Waiter>,
    claimed: bool,
}

impl Waiting {
    /// Waits for the pool to grant the slot. `None` once `cancellation`
    /// trips, even when a slot is free.
    async fn acquire(mut self, cancellation: &RunCancellation) -> Option<PoolPermit> {
        loop {
            if cancellation.is_cancelled() {
                return None;
            }
            if self.waiter.granted.load(Ordering::Acquire) {
                self.claimed = true;
                return Some(PoolPermit {
                    pool: Arc::clone(&self.pool),
                });
            }
            tokio::select! {
                biased;
                () = cancellation.cancelled() => return None,
                () = self.waiter.notify.notified() => {}
            }
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if self.claimed {
            return;
        }
        let mut state = self.pool.state();
        // `granted` only changes under this lock, so it cannot flip here.
        if self.waiter.granted.load(Ordering::Acquire) {
            state.active -= 1;
        } else {
            state
                .queue
                .retain(|queued| !Arc::ptr_eq(queued, &self.waiter));
        }
        state.grant_waiters();
    }
}

/// Where one run waits, shared by the run and those watching it.
#[derive(Clone, Default)]
pub struct QueueWatch(Arc<Mutex<Option<WaitingIn>>>);

/// The pool a run waits in, and its wait there.
struct WaitingIn {
    pool: Arc<Pool>,
    waiter: Arc<Waiter>,
}

impl QueueWatch {
    fn waiting_on(&self, waiting: &Waiting) {
        *self.current() = Some(WaitingIn {
            pool: Arc::clone(&waiting.pool),
            waiter: Arc::clone(&waiting.waiter),
        });
    }

    fn clear(&self) {
        *self.current() = None;
    }

    /// Where the run stands while it waits for capacity; `None` once it
    /// holds every slot it needs, or stopped waiting.
    pub fn place(&self) -> Option<QueuePlace> {
        let current = self.current();
        let WaitingIn { pool, waiter } = current.as_ref()?;
        pool.place(waiter)
    }

    fn current(&self) -> MutexGuard<'_, Option<WaitingIn>> {
        // Only ever replaced whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A run in line for capacity since [`AgentConcurrency::join`]. Dropping
/// it gives up its place.
pub struct QueuedRun {
    line: Line,
    watch: QueueWatch,
}

/// The queues a run waits in, by its capacity class.
enum Line {
    /// Rho, Antigravity: the global queue only. No nested pool:
    /// unlike Claude, there is no measured subscription fan-out limit to
    /// size one against.
    Global(Waiting),
    /// Claude: the Claude queue, then the global one, joined once the run
    /// has its Claude permit, so queued Claude work never holds a global
    /// slot and spare global slots stay available for Rho.
    ClaudeThenGlobal { claude: Waiting, global: Arc<Pool> },
}

impl QueuedRun {
    /// Where the run stands, for as long as it waits.
    pub fn watch(&self) -> QueueWatch {
        self.watch.clone()
    }

    /// Waits for every permit the run's line needs. Cancellation at either
    /// stage returns `None` and drops any permit already held, so capacity
    /// cannot leak.
    pub async fn acquire(self, cancellation: &RunCancellation) -> Option<RuntimePermits> {
        let Self { line, watch } = self;
        let permits = match line {
            Line::Global(global) => {
                global
                    .acquire(cancellation)
                    .await
                    .map(|total| RuntimePermits {
                        _total: total,
                        _claude: None,
                    })
            }
            Line::ClaudeThenGlobal { claude, global } => match claude.acquire(cancellation).await {
                None => None,
                Some(claude) => {
                    let global = global.join();
                    watch.waiting_on(&global);
                    global
                        .acquire(cancellation)
                        .await
                        .map(|total| RuntimePermits {
                            _total: total,
                            _claude: Some(claude),
                        })
                }
            },
        };
        watch.clear();
        permits
    }
}

impl AgentConcurrency {
    pub fn new(limits: ConcurrencyLimits) -> Self {
        Self {
            total: Pool::new(Budget::AgentConcurrency, limits.total),
            claude: Pool::new(Budget::ClaudeAgentConcurrency, Some(limits.claude_nested())),
            claude_requested: limits.claude_requested,
        }
    }

    /// The pools a config's `agent_concurrency` sizes, `None` for no cap.
    pub fn from_config(configured_total: Option<NonZeroUsize>) -> Self {
        Self::new(concurrency_limits(configured_total))
    }

    /// Replace the global cap, or lift it with `None`, which starts every
    /// waiting run but the Claude ones past their own cap. In-flight runs
    /// keep their slots; a lower cap only delays new acquires until `active`
    /// falls under the new limit. Claude nested capacity is
    /// `min(requested, total)`, and `requested` with no total.
    pub fn set_total(&self, total: Option<NonZeroUsize>) {
        let limits = ConcurrencyLimits {
            total: total.map(clamp_concurrency),
            claude_requested: self.claude_requested,
        };
        self.total.set_limit(limits.total);
        self.claude.set_limit(Some(limits.claude_nested()));
    }

    /// The global cap now; `None` for no cap.
    pub fn total_limit(&self) -> Option<NonZeroUsize> {
        self.total.limit()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn available_total(&self) -> usize {
        self.total.available()
    }

    #[cfg(test)]
    pub(crate) fn available_claude(&self) -> usize {
        self.claude.available()
    }

    /// Puts a run of `class` in line for capacity now: runs get capacity in
    /// the order they joined each queue.
    pub fn join(&self, class: CapacityClass) -> QueuedRun {
        self.join_with_watch(class, QueueWatch::default())
    }

    pub(crate) fn join_with_watch(&self, class: CapacityClass, watch: QueueWatch) -> QueuedRun {
        let line = match class {
            CapacityClass::Claude => Line::ClaudeThenGlobal {
                claude: self.claude.join(),
                global: Arc::clone(&self.total),
            },
            CapacityClass::Rho
            | CapacityClass::Antigravity
            | CapacityClass::Devin
            | CapacityClass::Kiro => Line::Global(self.total.join()),
        };
        let (Line::Global(first) | Line::ClaudeThenGlobal { claude: first, .. }) = &line;
        watch.waiting_on(first);
        QueuedRun { line, watch }
    }

    /// Puts a Rho run back in line for a global slot after it gave its slot
    /// back, with `watch` saying where it stands: at the front, ahead of the
    /// runs that have yet to start, since it started already.
    pub(crate) fn rejoin(&self, watch: &QueueWatch) -> QueuedRun {
        let waiting = self.total.join_at(QueueEnd::Front);
        watch.waiting_on(&waiting);
        QueuedRun {
            line: Line::Global(waiting),
            watch: watch.clone(),
        }
    }
}

/// Resolve startup limits from config plus the optional nested Claude env.
///
/// The global cap is `behavior.agent_concurrency` only. `RHO_CLAUDE_AGENT_CONCURRENCY`
/// still overrides the nested Claude cap. Both are clamped to
/// [`MAX_AGENT_CONCURRENCY`], and Claude is nested under the resolved total so
/// the env cannot open a 2N fan-out window.
pub(crate) fn concurrency_limits(configured_total: Option<NonZeroUsize>) -> ConcurrencyLimits {
    concurrency_limits_from_claude_env(
        std::env::var("RHO_CLAUDE_AGENT_CONCURRENCY")
            .ok()
            .as_deref(),
        configured_total,
    )
}

pub(crate) fn concurrency_limits_from_claude_env(
    claude_raw: Option<&str>,
    configured_total: Option<NonZeroUsize>,
) -> ConcurrencyLimits {
    ConcurrencyLimits {
        total: configured_total.map(clamp_concurrency),
        claude_requested: claude_raw
            .and_then(|value| value.parse().ok())
            .map_or(DEFAULT_CLAUDE_CONCURRENCY, clamp_concurrency),
    }
}

fn clamp_concurrency(value: NonZeroUsize) -> NonZeroUsize {
    value.min(MAX_AGENT_CONCURRENCY)
}

impl From<Budget> for wire::Budget {
    fn from(budget: Budget) -> Self {
        match budget {
            Budget::AgentConcurrency => Self::AgentConcurrency,
            Budget::ClaudeAgentConcurrency => Self::ClaudeAgentConcurrency,
        }
    }
}

impl From<QueuePlace> for wire::QueuePlace {
    fn from(place: QueuePlace) -> Self {
        let QueuePlace {
            budget,
            limit,
            position,
        } = place;
        // Both are bounded far below `u32::MAX`: the limit by
        // `MAX_AGENT_CONCURRENCY`, the position by the runs one daemon
        // spawns.
        let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        Self {
            budget: budget.into(),
            limit: count(limit),
            position: count(position),
        }
    }
}

#[cfg(test)]
#[path = "agent_concurrency_tests.rs"]
mod tests;
