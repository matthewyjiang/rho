//! Compacts a quiet session just before its provider's prompt cache runs
//! out, when that costs less than writing the conversation to the cache
//! again ([`quiet_step`] decides). Only a session the daemon marked for it
//! ([`LoadedSession::compact_when_quiet`]).
//!
//! It is `/handoff` without a prompt: the session starts over from a full
//! summary its own model writes on the cached prefix. Clients see an
//! `automatic` compaction, not a handoff: rho-ui up to 0.30.0 takes one that
//! stays on its model for `/handoff`, and hides the next reply. It holds the session
//! as a settings change does, so a prompt that arrives meanwhile waits for
//! it, then runs on the summary. The session stays loaded until then (see
//! `unload`). Nothing of this is saved: a daemon that starts again has read
//! no cache, so it compacts nothing.
//!
//! What reaches the session from outside its conversation doesn't hold it
//! back while it is still to come: a child's result, or the answer to a
//! question of its own, says what it is about (see
//! [`LoadedSession::held_back`]).
//!
//! The bot's chat isn't compacted while it misses a hook (see `bot_hooks`).
//!
//! The price it is decided on is that of the summary on the cached prefix.
//! If that request fails, `/handoff`'s other ways to summarize read the
//! conversation uncached, and may cost more than leaving it.

use std::{
    sync::{Arc, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use rho_protocol::DeleteWork;
use rho_sdk::CancellationToken;

use super::{now, KeepWarm, Warming, HOLD_POLL};
use crate::app::daemon_host::sessions::{
    engine::Engine,
    handoff::{self, NotHandedOff},
    hold::Held,
    queued::Queued,
    LoadedSession, TurnSlot,
};
use rho_sessions::{
    app::session_runtime::CancelCause,
    quiet_compaction::{quiet_step, CachedPrefix, QuietStep},
};

impl Warming {
    /// What the session's last request left cached, until a compaction was
    /// tried on it.
    fn cached_prefix(&self) -> Option<CachedPrefix> {
        Some(CachedPrefix {
            read_at: self.last_prefix_read?,
            tokens: self.cached_tokens,
        })
    }

    /// A compaction is tried on what is cached now: whatever comes of it,
    /// only another request earns the next.
    fn compaction_tried(&mut self) {
        self.cached_tokens = 0;
        self.quiet_compaction_due = false;
    }
}

impl KeepWarm {
    fn compacting(&self) -> MutexGuard<'_, Option<CancellationToken>> {
        // Only ever replaced whole.
        self.compacting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// A compaction under way, until dropped.
struct Compacting<'a> {
    keep: &'a KeepWarm,
    token: CancellationToken,
}

impl<'a> Compacting<'a> {
    fn begin(keep: &'a KeepWarm) -> Self {
        let token = CancellationToken::new();
        *keep.compacting() = Some(token.clone());
        Self { keep, token }
    }
}

impl Drop for Compacting<'_> {
    fn drop(&mut self) {
        *self.keep.compacting() = None;
    }
}

impl LoadedSession {
    /// Has the session compacted when it is quiet, for as long as it is
    /// loaded, where its provider is known to keep a prefix for `shortest`
    /// or longer: whoever opens it marks it again. Does nothing for a
    /// session whose idle turns the daemon does not take, nor when marked
    /// already.
    pub(in crate::app::daemon_host::sessions) fn compact_when_quiet(
        self: &Arc<Self>,
        shortest: Duration,
    ) {
        let Some(keep) = &self.cache_warm else {
            return;
        };
        if keep.compacts_quiet.set(shortest).is_err() {
            return;
        }
        if keep.pings {
            keep.changed.notify_one();
        } else {
            keep.start_watcher(self);
        }
    }

    /// Stops the session's compaction, if one is under way, and waits until
    /// it let go of the session, which keeps its conversation. A turn that
    /// waits behind it is stopped too, so with one it does nothing unless
    /// `work` says so.
    pub(in crate::app::daemon_host::sessions) async fn stop_quiet_compaction(
        &self,
        work: DeleteWork,
    ) {
        {
            let turn = self.turn();
            let job = self.jobs.get(&self.job);
            if work == DeleteWork::Refuse && job.is_some_and(|job| job.state.in_progress()) {
                return;
            }
            let compacting = self.cache_warm.as_ref().map(KeepWarm::compacting);
            let Some(stop) = compacting.and_then(|compacting| compacting.clone()) else {
                return;
            };
            stop.cancel();
            self.cancel_turn_for(&turn, CancelCause::Stopped);
        }
        drop(self.engine.lock().await);
    }

    /// Whether the session waits, loaded, for its compaction's time. Not
    /// once the cache it was for is gone, as after a change of model.
    pub(in crate::app::daemon_host::sessions) fn quiet_compaction_due(&self) -> bool {
        self.cache_warm.as_ref().is_some_and(|keep| {
            let warming = keep.warming();
            warming.quiet_compaction_due && warming.last_prefix_read.is_some()
        })
    }

    /// Compacts the marked session if it is quiet and its time has come.
    /// Returns when to look again; `None` when nothing is due before
    /// another turn.
    pub(super) async fn step_quiet_compaction(self: &Arc<Self>) -> Option<Instant> {
        let keep = self.cache_warm.as_ref()?;
        let shortest = *keep.compacts_quiet.get()?;
        // The turn's end looks again.
        if self.turn_under_way() {
            return None;
        }
        let config = self.settings.agent_config().await.ok()?;
        let step = {
            let Ok(engine) = self.engine.try_lock() else {
                return Some(now() + HOLD_POLL);
            };
            let runtime = engine.as_ref().and_then(Engine::as_rho)?;
            let mut warming = keep.warming();
            let metadata = warming.hold_on(runtime, &config);
            let now = now();
            let provider = runtime.current_model().provider;
            let step = if config.auto_compact && self.chat_misses().is_none() {
                quiet_step(
                    now,
                    warming.cached_prefix(),
                    config.providers.prompt_cache_ttl(&provider),
                    shortest,
                    metadata.as_ref(),
                )
            } else {
                QuietStep::Leave
            };
            warming.quiet_compaction_due = step != QuietStep::Leave;
            // A ping is due when the compaction is, and moves that on.
            let warmed = warming
                .warmer
                .progress(now, warming.last_prefix_read, warming.limits)
                .is_some();
            match step {
                QuietStep::Compact if warmed => QuietStep::LookAgain(now + HOLD_POLL),
                QuietStep::Compact | QuietStep::LookAgain(_) | QuietStep::Leave => step,
            }
        };
        match step {
            QuietStep::Leave => None,
            QuietStep::LookAgain(due) => Some(due),
            QuietStep::Compact => self.compact_quiet(keep).await,
        }
    }

    /// Whether something has the session, or a message or a result waits for
    /// a turn, which is about to start. `turn` is its turn lock, held.
    fn held_back(&self, turn: &TurnSlot) -> bool {
        self.taken(turn)
            || self.queue.runs_on()
            || self
                .background
                .awaited()
                .is_some_and(|work| work.has_result())
    }

    /// Compacts the session now, or returns when to look again if something
    /// has it: until the cache runs out, it may still get quiet.
    async fn compact_quiet(self: &Arc<Self>, keep: &KeepWarm) -> Option<Instant> {
        let look_again = Some(now() + HOLD_POLL);
        // Under the turn lock, as a settings change queues.
        let (held, queued, stop) = {
            let mut turn = self.turn();
            if self.held_back(&turn) {
                return look_again;
            }
            let Ok(held) = Held::change(self, &mut turn) else {
                return look_again;
            };
            let stop = Compacting::begin(keep);
            (held, Queued::join(&self.engine), stop)
        };
        let mut engine = queued.acquire().await;
        // Dropped before the engine, so whoever waited for that finds the
        // session free.
        let (_held, stop) = (held, stop);
        // `None`: the daemon's stop took it.
        let runtime = engine.as_mut().and_then(Engine::as_rho_mut)?;
        keep.warming().compaction_tried();
        if runtime.has_background_compaction() {
            return None;
        }
        let config = self.config();
        // Refused only while an earlier compaction is not saved, which the
        // next prompt reports.
        let planned = runtime
            .restart_handoff(/*instructions*/ None, &config)
            .await
            .ok()
            .flatten()?
            .into_quiet_compaction();
        let prompt = runtime.begin_change();
        // From here on, stopping it cancels the prompt.
        if stop.token.is_cancelled() {
            return None;
        }
        let result = handoff::run(self, runtime, &prompt, planned, &config).await;
        if let Err(NotHandedOff::Failed { error, .. }) = result {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::cache_warm::quiet",
                session = %self.id,
                error = format!("{error:#}"),
                "could not compact the quiet session"
            );
        }
        None
    }
}

#[cfg(test)]
#[path = "quiet_tests.rs"]
mod tests;
