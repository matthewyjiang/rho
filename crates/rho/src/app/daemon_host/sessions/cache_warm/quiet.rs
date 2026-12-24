//! Compacts a quiet session just before its provider's prompt cache runs
//! out, when that costs less than writing the conversation to the cache
//! again ([`quiet_step`] decides). Only a session the daemon marked for it
//! ([`LoadedSession::compact_when_quiet`]).
//!
//! It is `/handoff` without a prompt: the session starts over from a full
//! summary its own model writes on the cached prefix. It holds the session
//! as a settings change does, so a prompt that arrives meanwhile waits for
//! it, then runs on the summary. The session stays loaded until then (see
//! `unload`). Nothing of this is saved: a daemon that starts again has read
//! no cache, so it compacts nothing.
//!
//! The price it is decided on is that of the summary on the cached prefix.
//! If that request fails, `/handoff`'s other ways to summarize read the
//! conversation uncached, and may cost more than leaving it.

use std::{
    sync::{atomic::Ordering, Arc},
    time::Instant,
};

use super::{now, KeepWarm, Warming, HOLD_POLL};
use crate::{
    app::daemon_host::sessions::{
        engine::Engine,
        handoff::{self, NotHandedOff},
        hold::Held,
        queued::Queued,
        LoadedSession,
    },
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

impl LoadedSession {
    /// Has the session compacted when it is quiet, for as long as it is
    /// loaded: whoever opens it marks it again. Does nothing for a session
    /// whose idle turns the daemon does not take, nor when marked already.
    #[expect(dead_code, reason = "the chat bot's sessions are the first marked")]
    pub(in crate::app::daemon_host::sessions) fn compact_when_quiet(self: &Arc<Self>) {
        let Some(keep) = &self.cache_warm else {
            return;
        };
        if keep.compacts_quiet.swap(true, Ordering::Relaxed) {
            return;
        }
        if keep.pings {
            keep.changed.notify_one();
        } else {
            keep.start_watcher(self);
        }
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
        let keep = self
            .cache_warm
            .as_ref()
            .filter(|keep| keep.compacts_quiet.load(Ordering::Relaxed))?;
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
            let step = quiet_step(
                now(),
                warming.cached_prefix(),
                warming.limits.ttl,
                metadata.as_ref(),
            );
            warming.quiet_compaction_due = step != QuietStep::Leave;
            step
        };
        match step {
            QuietStep::Leave => None,
            QuietStep::LookAgain(due) => Some(due),
            QuietStep::Compact => self.compact_quiet(keep).await,
        }
    }

    /// Compacts the session now, or returns when to look again if something
    /// has it: until the cache runs out, it may still get quiet.
    async fn compact_quiet(self: &Arc<Self>, keep: &KeepWarm) -> Option<Instant> {
        let look_again = Some(now() + HOLD_POLL);
        // Under the turn lock, as a settings change queues.
        let (_held, queued) = {
            let mut turn = self.turn();
            if self.at_work(&turn) || self.queue.runs_on() || self.wake_held() {
                return look_again;
            }
            let Ok(held) = Held::change(self, &mut turn) else {
                return look_again;
            };
            (held, Queued::join(&self.engine))
        };
        let mut engine = queued.acquire().await;
        // `None`: the daemon's stop took it.
        let runtime = engine.as_mut().and_then(Engine::as_rho_mut)?;
        keep.warming().compaction_tried();
        let config = self.config();
        // Refused only while an earlier compaction is not saved, which the
        // next prompt reports.
        let planned = runtime
            .restart_handoff(/*instructions*/ None, &config)
            .await
            .ok()
            .flatten()?;
        let prompt = runtime.begin_change();
        let result = handoff::run(self, runtime, &prompt, planned, &config).await;
        if let Err(NotHandedOff::Failed { error, .. }) = result {
            tracing::warn!(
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
