//! A turn's time limit and its reasoning deadline, which cancel it.

use std::{future::Future, time::Duration};

use rho_sdk::{provider::PersistentReasoningTurn, CancellationToken};
use tokio::time::Instant;

use super::{super::LoadedSession, Ran};
use crate::app::session_runtime::{CancelCause, REASONING_DEADLINE_REACHED};

/// A turn's time limit (#1669), counted from when the daemon took its
/// prompt, waiting for the session included: the limit is the caller's
/// wall clock.
#[derive(Clone, Copy, Debug)]
pub(in crate::app::daemon_host::sessions) struct TurnLimit {
    timeout_ms: u64,
    deadline: Instant,
}

impl TurnLimit {
    pub(in crate::app::daemon_host::sessions) fn starting_now(timeout_ms: u64) -> Self {
        Self {
            timeout_ms,
            deadline: Instant::now() + Duration::from_millis(timeout_ms),
        }
    }
}

/// Runs `turn` to its end, cancelling it once `limit` passes. The deadline
/// goes first, so a limit already past cancels the turn before it saves its
/// prompt. Returns, beside how it ended, the limit in milliseconds when it
/// cancelled the turn: not when a client's cancel came first and the turn
/// was still winding down at the deadline.
pub(super) async fn within_limit<T>(
    session: &LoadedSession,
    limit: Option<TurnLimit>,
    cancel: &CancellationToken,
    turn: impl Future<Output = T>,
) -> (T, Option<u64>) {
    tokio::pin!(turn);
    tokio::select! {
        biased;
        timeout_ms = expired(limit) => {
            let timed_out = (!cancel.is_cancelled()).then_some(timeout_ms);
            if timed_out.is_some() {
                session.cancel_turn_for(&session.turn(), CancelCause::TimeLimit);
            }
            (turn.await, timed_out)
        }
        ended = &mut turn => (ended, None),
    }
}

/// Waits until `limit` passes, and returns it in milliseconds; forever
/// without one.
async fn expired(limit: Option<TurnLimit>) -> u64 {
    match limit {
        Some(TurnLimit {
            timeout_ms,
            deadline,
        }) => {
            tokio::time::sleep_until(deadline).await;
            timeout_ms
        }
        None => std::future::pending().await,
    }
}

/// Wake an out-of-provider wait too, draining the run through the normal
/// cancellation path so paired tool results and the cutoff are saved.
pub(super) async fn within_reasoning_deadline(
    session: &LoadedSession,
    deadline: Option<&PersistentReasoningTurn>,
    turn: impl Future<Output = anyhow::Result<Ran>>,
) -> anyhow::Result<Ran> {
    let Some(deadline) = deadline else {
        return turn.await;
    };
    tokio::pin!(turn);
    if deadline.deadline().remaining().is_zero() {
        session.hold_wake();
        anyhow::bail!(REASONING_DEADLINE_REACHED);
    }
    let ended = tokio::select! {
        biased;
        () = deadline.expired() => {
            session.cancel_turn_for(&session.turn(), CancelCause::ReasoningDeadline);
            turn.await
        }
        ended = &mut turn => ended,
    };
    if deadline.deadline().remaining().is_zero() {
        session.hold_wake();
        anyhow::bail!(REASONING_DEADLINE_REACHED);
    }
    ended
}
