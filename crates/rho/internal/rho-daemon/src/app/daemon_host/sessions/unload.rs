//! Unloading idle sessions (#1661). A loaded session holds its file's lease,
//! which keeps every other rho process from opening it, and its MCP
//! servers. Once it sits idle for the daemon's grace, the daemon tears it
//! down; the next prompt or attach reopens it from its file. A session that
//! has saved nothing yet has no file to reopen from, so it is discarded
//! instead: torn down the same way, and its job forgotten, so the daemon
//! lists it no more and a request for it finds nothing saved; the empty
//! folder the daemon made for it goes too (see `dropped_folder`). A saved
//! one's job stays, unless a reopen registered it and nothing used it since.
//! An unloaded session that watches a pull request, whose client asked for
//! daemon turns, leaves its opening in memory, so news can reopen it with its
//! client's own environment and MCP servers (see `pull_request_wake`).
//!
//! A session is busy, never idle, while a turn or a subagent writes it, a
//! settings change is queued on it or applying, a delete holds it, a client
//! follows it, or background work its prompts started runs on or holds a
//! result, or a turn it started in another session through session control
//! runs on or left a notice it has not taken (see `peer_wake`), or, as one
//! that reports to its starter, it owes its starter word of its work, all of
//! which an unload would lose. Nor is one that is to be compacted before its
//! provider's cache runs out (see `cache_warm/quiet.rs`), or whose queue has a
//! message that runs by itself (see `queue`).
//!
//! A sweep every grace marks each idle session idle from then, and unloads
//! or discards one a sweep already marked a grace ago, so a session leaves
//! between one and two graces after it went idle. Sweeps mark a busy
//! session in use, and so do a prompt and an attach. Each happens under the
//! session's turn lock, which the sweep decides under, so a request either
//! uses the session before the sweep sees it, keeping it, or finds it gone
//! and looks it up again: that reopens an unloaded session, and finds
//! nothing saved for a discarded one.

use std::{
    collections::HashSet,
    sync::{Arc, TryLockError},
    time::Duration,
};

use rho_sdk::SessionId;
use tokio::time::Instant;

use super::{
    engine::Engine,
    kept_loaded::KeptBy,
    self_questions::OwnQuestions,
    worktree::{Act, Prune},
    LoadedSession, Sessions, TurnSlot,
};
use crate::app::daemon_host::jobs::SessionJob;
use rho_sessions::app::{background_delivery::CountedWork, peer_sessions::PeerInbox};

/// How long a session sits idle before the daemon unloads or discards it,
/// unless `rho daemon run --unload-idle-after` says otherwise.
//
// Reopening costs little, so this need only span a client's reconnect, such
// as a TUI restart or a frontend switching back to a session. Measured on a
// debug build, 15 sessions each, as cold minus warm attach: 7 ms median
// (26 ms max) with the fixture config, 10 ms (28 ms) with a real config,
// 21 ms (41 ms) with a stdio MCP server added. A tripwire past that, not a
// measured reconnect gap. The price of a longer one: another process, such
// as the TUI, is refused an idle session as in use for up to twice this.
// `rho daemon run --help` and docs/daemon.md state it; keep them in step.
pub const UNLOAD_IDLE_AFTER: Duration = Duration::from_secs(60);

/// Whether a session is in use, idle, or unloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Residency {
    /// Used since the last sweep, or a turn runs or a client follows it.
    InUse,
    /// Idle at every sweep since this one.
    IdleSince(Instant),
    /// Unloaded or discarded: a request that found the session before then
    /// looks it up again.
    Unloaded,
}

impl Residency {
    /// Marks the session in use unless it was unloaded; whether it is still
    /// loaded.
    pub(super) fn mark_in_use(&mut self) -> bool {
        match self {
            Self::Unloaded => false,
            Self::InUse | Self::IdleSince(_) => {
                *self = Self::InUse;
                true
            }
        }
    }
}

impl Sessions {
    /// Sweeps the loaded sessions every `grace`, unloading or discarding
    /// those idle for it, until the daemon starts stopping.
    pub(in crate::app::daemon_host) async fn unload_idle(&self, grace: Duration) {
        loop {
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = tokio::time::sleep(grace) => {}
            }
            self.sweep(grace).await;
        }
    }

    /// Marks each loaded session idle, or unloads or discards it once it was
    /// idle for `grace`. Once one leaves, the memory its transcript took goes
    /// back to the system.
    pub(super) async fn sweep(&self, grace: Duration) {
        let sessions: Vec<_> = self
            .loaded()
            .iter()
            .map(|(id, session)| (id.clone(), Arc::clone(session)))
            .collect();
        let mut left = false;
        for (id, session) in sessions {
            left |= self.unload_if_idle(&id, &session, grace).await;
        }
        // After the loop, which held the last reference to each session
        // that left. A reset replay or a title still in flight may hold one
        // a little longer; the next sweep that unloads returns that too.
        // It walks the allocator's arenas, so off the async workers.
        if left {
            let _ =
                tokio::task::spawn_blocking(rho_daemon_link::daemon::release_freed_memory).await;
        }
    }

    /// Takes each session, loaded as its id, out of `loaded` and marks it
    /// unloaded, all or none: none when the daemon is stopping or an id now
    /// names another session; whether it did. Each comes with its turn
    /// lock, held, so a request either used the session before this or
    /// finds it gone and looks it up again. Under the lock `begin_stop`
    /// takes, so a stop either drains the sessions first or finds them gone.
    /// Lock order: the turn locks, then `loaded`.
    pub(super) fn evict(
        &self,
        sessions: &mut [(&SessionId, &Arc<LoadedSession>, &mut TurnSlot)],
    ) -> bool {
        let mut loaded = self.loaded();
        let current = sessions.iter().all(|(id, session, _)| {
            loaded
                .get(*id)
                .is_some_and(|loaded| Arc::ptr_eq(loaded, session))
        });
        if self.stopping.is_cancelled() || !current {
            return false;
        }
        for (id, _, turn) in sessions {
            loaded.remove(*id);
            if let Some(guest) = turn.guest.take() {
                guest.cancel();
            }
            turn.residency = Residency::Unloaded;
        }
        true
    }

    /// Unloads `session`, loaded as `id`, or discards it when it saved
    /// nothing, if a sweep marked it idle `grace` ago and it is idle still;
    /// marks it idle or in use otherwise. Whether it left.
    async fn unload_if_idle(
        &self,
        id: &SessionId,
        session: &Arc<LoadedSession>,
        grace: Duration,
    ) -> bool {
        // Both held from the decision until the session is torn down and a
        // discarded one's job forgotten. The stop waits for the first. A
        // reopen waits for the second, since the old runtime holds the
        // session's file until it is torn down.
        let _unloading = self.unloading.read().await;
        // Never waited for: a slow delete would hold up every other session's
        // unload. The next sweep looks at this one again.
        let Some(_reopening) = self.reopening.try_lock(id) else {
            return false;
        };
        let mut staged = None;
        let (idle_since, runtime) = loop {
            {
                let mut turn = session.turn();
                let mut kept_by = session.kept_by(&turn);
                if self.queue_due(session) {
                    kept_by.push(KeptBy::Queue);
                }
                let busy = !kept_by.is_empty();
                let now = Instant::now();
                // One gone since the sweep listed it says nothing more.
                if turn.residency != Residency::Unloaded {
                    for long in turn.kept.found(&kept_by, now) {
                        long.log(id);
                    }
                }
                let idle_since = match turn.residency {
                    Residency::Unloaded => return false,
                    Residency::InUse | Residency::IdleSince(_) if busy => {
                        turn.residency = Residency::InUse;
                        return false;
                    }
                    Residency::InUse => {
                        turn.residency = Residency::IdleSince(now);
                        return false;
                    }
                    Residency::IdleSince(since) if now.duration_since(since) < grace => {
                        return false;
                    }
                    Residency::IdleSince(since) => since,
                };
                let Ok(mut slot) = session.engine.try_lock() else {
                    return false;
                };
                if staged.is_some() || slot.as_ref().is_none_or(Engine::is_saved) {
                    if !self.evict(&mut [(id, session, &mut *turn)]) {
                        return false;
                    }
                    break (idle_since, slot.take());
                }
            }
            // Recheck idleness and the actual engine after staging. A prompt,
            // attach or stop may have won while the turn lock was free.
            let Ok(retirement) = self.stage_discard(session).await else {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::unload", "keeping idle session whose uploads could not be retired");
                return false;
            };
            staged = Some(retirement);
        };
        // Evicted, so no turn can save it now. `None`: the stop took it.
        let saved = runtime.as_ref().is_none_or(Engine::is_saved);
        if let Some(retirement) = staged.flatten().filter(|_| !saved) {
            self.record_discards(id, vec![retirement], std::iter::empty());
        }
        self.drain_uploads(session).await;
        if !saved {
            match self.retire_discarded(id).await {
                Ok(true) => {
                    self.complete_discards(id);
                }
                Ok(false) => (),
                Err(_) => {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::unload", "could not retire discarded session uploads")
                }
            }
        }
        if saved {
            session.background.keep_untold();
        }
        if let Some(runtime) = runtime {
            runtime.shutdown().await;
        }
        let idle_for = idle_since.elapsed();
        if saved {
            // Under the reopen lock still, so no reopen runs before it.
            self.retain_opening(id, session);
            self.jobs.forget_unused(&session.job);
            tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::unload",
                session = %id,
                job = %session.job,
                ?idle_for,
                unload_idle_after = ?grace,
                "unloaded idle session"
            );
        } else {
            // Nothing on disk could reopen a session that saved nothing, so
            // its job goes with it, and so does its worktree when cleanup
            // may remove it unasked; a later pass checks one it keeps.
            let record = self.jobs.get(&session.job);
            self.forget_session(id);
            if let Some(record) = record {
                self.prune_worktree(&record, Prune::Unasked, Act::Remove)
                    .await;
            }
            self.remove_dropped_folders(HashSet::from([session.workspace.clone()]))
                .await;
            tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::unload",
                session = %id,
                job = %session.job,
                ?idle_for,
                unload_idle_after = ?grace,
                "discarded unsaved idle session"
            );
        }
        true
    }
}

impl Sessions {
    /// How many loaded sessions with no turn under way have work of their
    /// own a restart would cut short, which keeps an upgrade waiting
    /// (#1713): background work their prompts started, unless a client held
    /// its results (`rho/session/background/hold`), a queued settings
    /// change, an open upload, or a followed session with nothing saved yet
    /// that a restarted daemon could not reopen. Turns under way are the job
    /// registry's to count.
    pub(in crate::app::daemon_host) fn upgrade_blockers(&self) -> usize {
        // Collected first: the turn lock comes before `loaded`, never after.
        let loaded: Vec<_> = self
            .loaded()
            .iter()
            .map(|(id, session)| (id.clone(), Arc::clone(session)))
            .collect();
        // Asked once: the registry's lock is a busy one.
        let busy = self.jobs.busy_sessions();
        loaded
            .iter()
            .filter(|(id, session)| {
                !busy.contains(id)
                    && (session.keeps_upgrade_waiting()
                        || self.queue_due(session)
                        || self.has_active_upload(session))
            })
            .count()
    }
}

impl LoadedSession {
    /// Whether restarting the daemon would cut short work of the session's
    /// own; see [`Sessions::upgrade_blockers`]. Waits for no lock: a client
    /// of another build gets its hello answered only after this count.
    fn keeps_upgrade_waiting(&self) -> bool {
        let turn = match self.turn.try_lock() {
            Ok(turn) => turn,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            // Whoever holds it starts, ends or changes something there.
            Err(TryLockError::WouldBlock) => return true,
        };
        if turn.hold.is_some() {
            return true;
        }
        drop(turn);
        match self.engine.try_lock() {
            Ok(runtime) => runtime.as_ref().is_some_and(|runtime| {
                self.background_keeps(runtime) || (!runtime.is_saved() && self.feed.followed())
            }),
            // A turn that just ended, or a change, still holds it.
            Err(_) => true,
        }
    }

    /// Whether a turn, a settings change, a delete or a guest has the
    /// session. `turn` is its turn lock, held.
    pub(super) fn taken(&self, turn: &TurnSlot) -> bool {
        self.taken_by(turn).next().is_some()
    }

    /// What has the session, as [`Self::taken`] says.
    fn taken_by(&self, turn: &TurnSlot) -> impl Iterator<Item = KeptBy> {
        let turn_runs = matches!(self.jobs.session_job(&self.id), SessionJob::Busy(_));
        let guest = turn.guest.as_ref().is_some_and(|end| !end.is_cancelled());
        holding([
            (KeptBy::Turn, turn_runs),
            (KeptBy::Hold, turn.hold.is_some()),
            (KeptBy::Guest, guest),
        ])
    }

    /// Everything that keeps the session from being idle, but for its queue,
    /// which [`Sessions::queue_due`] tells. `turn` is its turn lock, held.
    fn kept_by(&self, turn: &TurnSlot) -> Vec<KeptBy> {
        self.taken_by(turn)
            .chain(self.runtime_keeps())
            .chain(self.word_keeps())
            .chain(holding([
                (KeptBy::Client, self.feed.followed()),
                (KeptBy::QuietCompaction, self.quiet_compaction_due()),
            ]))
            .collect()
    }

    /// Whether the session waits on word only it, loaded, takes or gives,
    /// which unloading it would drop: peer notices it has not heard, word
    /// of its work it owes its starter, which it waits loaded to report, or
    /// its own questions, answerable only while it is loaded.
    pub(super) fn waits_on_word(&self) -> bool {
        self.word_keeps().next().is_some()
    }

    /// [`Self::waits_on_word`], also during a turn, which owes its starter
    /// word until it ends.
    pub(super) fn waits_on_others(&self) -> bool {
        self.word_keeps()
            .any(|word| !matches!(word, KeptBy::OwedWord))
    }

    /// The word the session waits on, as [`Self::waits_on_word`] says.
    fn word_keeps(&self) -> impl Iterator<Item = KeptBy> {
        let inbox = self.peer_wake.inbox();
        let own_questions = self.own_questions.as_ref();
        holding([
            (
                KeptBy::AwaitedWord,
                inbox.is_some_and(PeerInbox::outstanding),
            ),
            (KeptBy::OwedWord, self.peer_wake.owes_word()),
            (
                KeptBy::OwnQuestion,
                own_questions.is_some_and(OwnQuestions::outstanding),
            ),
            (KeptBy::BotApproval, self.has_bot_approvals()),
        ])
    }

    /// Whether the session's runtime keeps it loaded: background work its
    /// prompts started runs on or holds a result, which a teardown would
    /// stop or drop (see [`Self::background_keeps`]). So does a runtime in
    /// use, as by a turn, even one that just ended, or a settings change.
    fn runtime_keeps(&self) -> Option<KeptBy> {
        match self.engine.try_lock() {
            Ok(runtime) => runtime
                .as_ref()
                .is_some_and(|runtime| self.background_keeps(runtime))
                .then_some(KeptBy::BackgroundWork),
            Err(_) => Some(KeptBy::RuntimeInUse),
        }
    }

    /// Whether background work of the session's, which `runtime` runs,
    /// keeps it loaded and a daemon upgrade waiting: none once a client
    /// held its results, as one that stopped the session's work does; only
    /// what still runs once the daemon gave up waking it for the result it
    /// holds (see `idle_wake`), since nothing will deliver that result
    /// before a later turn, and counting it would keep the session, and
    /// every upgrade, waiting for good.
    fn background_keeps(&self, runtime: &Engine) -> bool {
        let counted = match self.wake_given_up() {
            true => CountedWork::Live,
            false => CountedWork::Results,
        };
        matches!(runtime, Engine::Acp(turns) if turns.writer().is_some())
            || (!self.wake_held() && runtime.has_background_work(counted))
    }
}

/// Those of `conditions` that hold.
fn holding<const N: usize>(conditions: [(KeptBy, bool); N]) -> impl Iterator<Item = KeptBy> {
    conditions
        .into_iter()
        .filter_map(|(by, holds)| holds.then_some(by))
}

#[cfg(test)]
#[path = "unload_tests.rs"]
mod tests;
