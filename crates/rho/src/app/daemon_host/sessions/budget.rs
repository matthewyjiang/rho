//! A started session's turn in the daemon-wide agent budget (#1714).
//!
//! The turns of a session another session started share
//! `behavior.agent_concurrency` with subagent runs: each waits `queued` for
//! a slot before it runs. Unlike a subagent run, such a turn can wait on
//! others: on a person's answer, or on the sessions and subagents it
//! started, which may need a slot from the same budget. So it holds its slot
//! only while it runs alone (`JobRegistry::runs_alone`): `running`, with
//! nothing it started under way. Otherwise it lends the slot back to the
//! budget and works on without one: its tools run, and its subagents and the
//! sessions it started take the slot.
//!
//! A turn without a slot takes one, in line, before each model request and
//! compaction its run makes ([`ModelSlot`], the runtime's
//! [`rho_sdk::ModelRequestGate`]): its job is requeued, `queued` to clients
//! with its place in line, until it has one. It gives the slot back once the
//! request ends, or keeps it for the turn when the turn runs alone again. So
//! no more than `agent_concurrency` budgeted runs make those requests at
//! once; the turn's smaller side calls (its title, the permission
//! classifier, the advisor) go ungated.
//!
//! A turn holds a slot only while it waits on no other job, or for one
//! request, which waits on no job. A subagent run, though, holds its slot
//! for its whole run, even while it waits for an answer to its question; a
//! session that started it and would answer through `sessions answer` may
//! then wait for that very slot, until a person answers or the question
//! expires. An idle starter's wake turn waited the same way before turns
//! took slots for their requests.

use std::{
    convert::Infallible,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use futures_util::FutureExt;
use rho_sdk::{CancellationToken, ModelRequestGate, ModelRequestGateFuture, ModelRequestPermit};

use super::{
    super::{
        jobs::{JobEvent, JobId, JobRegistry, JobState},
        subagents::{TurnBudget, TurnLine},
        wire::state_event,
    },
    turn::DaemonView,
    LoadedSession,
};
use crate::app::agent_concurrency::RuntimePermits;

/// A turn cancelled, or stopped by the daemon's stop, while it waited for
/// its first slot.
pub(super) struct Withdrawn;

/// What a turn runs with in the budget.
pub(super) enum Slot {
    /// Nothing: a person's session's turn.
    Unbudgeted,
    /// The slot it was admitted with, and the line to take one again.
    Budgeted {
        permits: RuntimePermits,
        line: TurnLine,
    },
}

/// Waits for the turn's first slot, its job `queued` until it has one and
/// then `running`; at once without a `budget`. The request that sent the
/// prompt learns the turn began as soon as it must wait, so it does not wait
/// for capacity; a slot free at once, or a cancel already sent, leaves that
/// to the turn, as for a person's session.
pub(super) async fn admit(
    view: &mut DaemonView,
    budget: Option<Box<TurnBudget>>,
    cancel: &CancellationToken,
    stopping: &CancellationToken,
) -> Result<Slot, Withdrawn> {
    let Some(budget) = budget else {
        return Ok(Slot::Unbudgeted);
    };
    let TurnBudget {
        queued,
        line,
        listing: _listing,
    } = *budget;
    let acquire = queued.acquire(cancel);
    tokio::pin!(acquire);
    let permits = match acquire.as_mut().now_or_never() {
        Some(permits) => permits,
        None => {
            // Answered as begun, but not recorded so: nothing ran yet, so
            // a later daemon runs the prompt when it is sent again.
            view.accepted();
            tokio::select! {
                biased;
                () = stopping.cancelled() => None,
                permits = &mut acquire => permits,
            }
        }
    }
    .ok_or(Withdrawn)?;
    view.session.admitted();
    Ok(Slot::Budgeted { permits, line })
}

impl Slot {
    /// Runs `turn`, the turn of `session`, lending the slot whenever the
    /// turn does not run alone; the session's [`ModelSlot`] takes one again
    /// for the turn's model requests while it is lent.
    pub(super) async fn lend_while_waiting<T>(
        self,
        session: &Arc<LoadedSession>,
        turn: impl Future<Output = T>,
    ) -> T {
        match self {
            Self::Unbudgeted => turn.await,
            Self::Budgeted { permits, line } => {
                let model = &session.model_slot;
                let _turn = model.budget(Budgeted {
                    held: Some(permits),
                    line,
                    session: Arc::downgrade(session),
                });
                tokio::select! {
                    biased;
                    ended = turn => ended,
                    never = lend_while_not_alone(model, &session.jobs, &session.job) => match never {},
                }
            }
        }
    }
}

/// Gives the turn's slot back whenever `job` does not run alone. Runs until
/// the turn drops it.
async fn lend_while_not_alone(model: &ModelSlot, jobs: &JobRegistry, job: &JobId) -> Infallible {
    loop {
        let changed = jobs.changed();
        tokio::pin!(changed);
        changed.as_mut().enable();
        if !jobs.runs_alone(job) && model.give_back() {
            tracing::debug!(%job, "lent a started session's slot while it waits");
        }
        changed.await;
    }
}

/// The agent budget's say over a session's model requests (see the module
/// doc). Budgeted only while a turn another session started runs; a
/// person's turn sends its requests at once.
#[derive(Default)]
pub(super) struct ModelSlot(Mutex<Option<Budgeted>>);

/// The budgeted turn under way.
struct Budgeted {
    /// Its slot, while it holds one.
    held: Option<RuntimePermits>,
    line: TurnLine,
    /// Its session, whose job shows it queued while it waits for a slot.
    session: Weak<LoadedSession>,
}

/// The budgeted turn's time on a [`ModelSlot`], which ends, and gives back
/// any slot it holds, when dropped.
struct BudgetedTurn<'a>(&'a ModelSlot);

impl Drop for BudgetedTurn<'_> {
    fn drop(&mut self) {
        *self.0.state() = None;
    }
}

impl ModelSlot {
    fn budget(&self, turn: Budgeted) -> BudgetedTurn<'_> {
        *self.state() = Some(turn);
        BudgetedTurn(self)
    }

    /// Gives the turn's slot back; whether it held one.
    fn give_back(&self) -> bool {
        self.state()
            .as_mut()
            .and_then(|turn| turn.held.take())
            .is_some()
    }

    fn state(&self) -> MutexGuard<'_, Option<Budgeted>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ModelRequestGate for ModelSlot {
    fn admit<'a>(&'a self, _session_id: &'a rho_sdk::SessionId) -> ModelRequestGateFuture<'a> {
        Box::pin(async move {
            let (line, session) = match &*self.state() {
                Some(Budgeted {
                    held: None,
                    line,
                    session,
                }) => (line.clone(), session.clone()),
                // A request made while the turn holds its slot runs on it,
                // even if the turn lends it before the request ends: only a
                // job the turn did not start, such as a person's prompt to a
                // session it started, can make it lend mid-request.
                Some(Budgeted { held: Some(_), .. }) | None => {
                    return ModelRequestPermit::free();
                }
            };
            let (queued, listing) = line.join();
            // Only dropping this wait, as a cancel does, ends it.
            let never = CancellationToken::new();
            let acquire = queued.acquire(&never);
            tokio::pin!(acquire);
            let permits = match acquire.as_mut().now_or_never() {
                Some(permits) => permits,
                None => {
                    let _requeued = session.upgrade().and_then(Requeued::of);
                    acquire.await
                }
            };
            drop(listing);
            let Some(permits) = permits else {
                tracing::error!(
                    "an uncancelled wait for a slot ended without one; the request goes unbudgeted"
                );
                return ModelRequestPermit::free();
            };
            match (&mut *self.state(), session.upgrade()) {
                (Some(turn), Some(session))
                    if turn.held.is_none() && session.jobs.runs_alone(&session.job) =>
                {
                    turn.held = Some(permits);
                    ModelRequestPermit::free()
                }
                (Some(_) | None, _) => ModelRequestPermit::holding(permits),
            }
        })
    }
}

/// A turn's job requeued while its request waits for a slot, running again
/// when dropped, as the wait ends or is dropped.
struct Requeued(Arc<LoadedSession>);

impl Requeued {
    /// Requeues `session`'s job, when it is running; one waiting for input
    /// stays so.
    fn of(session: Arc<LoadedSession>) -> Option<Self> {
        session
            .record_from(&JobState::Running, JobEvent::SlotWanted)
            .then_some(Self(session))
    }
}

impl Drop for Requeued {
    fn drop(&mut self) {
        // A requeued turn whose background tool asked meanwhile stays
        // waiting for its answer.
        self.0.record_from(&JobState::Requeued, JobEvent::Admitted);
    }
}

impl LoadedSession {
    /// Records `event` on the session's job while it is `from`, and tells
    /// attached clients where it left the job; whether it applied. Under
    /// the turn lock, as the turn's start and end are told, and with the
    /// feed's (see [`super::feed::Feed::publish_change`]), as its progress
    /// is.
    fn record_from(&self, from: &JobState, event: JobEvent) -> bool {
        let _turn = self.turn();
        self.feed.publish_change(|| {
            let moved = self
                .jobs
                .record_from(&self.job, from, event)
                .inspect_err(|error| {
                    tracing::warn!(job = %self.job, %error, "could not record a turn's progress");
                })
                .ok()
                .flatten();
            (moved.is_some(), moved.map(|moved| state_event(&moved)))
        })
    }
}
