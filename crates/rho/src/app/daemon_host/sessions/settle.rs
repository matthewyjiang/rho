//! Whether a loaded session is settled: no turn is under way, and neither
//! the daemon nor the session's host will start one for work the session
//! waits on. Its clients follow it as [`rho_protocol::SessionEvent::Activity`]
//! (see `feed`), which `wait` of `rho mcp serve` returns on.
//!
//! Settled is not "nothing runs": a session whose prompts hold until their
//! work finishes (`BackgroundWait::HoldPrompt`) is never woken, so it
//! settles once its turn ends, even a cancelled one that left a subagent
//! running. A session the daemon or its host wakes is active while work it
//! waits on (see `awaited`) runs or holds a result no turn took, unless the
//! waker gave up: a delivery turn that ended without taking its result,
//! with nothing left running, is not started again (see `idle_wake`), and a
//! host whose wake watcher could not be armed never wakes the session (see
//! `t3_wake`). A turn starting clears that.
//!
//! The level is reported as the session is added, as each turn starts (by
//! the feed, ahead of the turn's state) and ends, as its background work
//! starts or ends, and as its waker gives up. Each report reads the work
//! under the feed's lock, taking only the work's own locks, never the
//! turn's or the runtime's.
//!
//! A settled session that reports to its starter may never report on its
//! own: [`LoadedSession::stop_unreported`] decides, and may queue a notice
//! in its starter's inbox, whose lock is a leaf.

use std::sync::atomic::Ordering;

use super::{super::jobs::Delivered, LoadedSession, TurnSlot};
use crate::app::session_runtime::BackgroundWait;

impl LoadedSession {
    /// Tells the session's clients whether it is settled, if that changed
    /// since they were last told; a settled session that owes its starter
    /// a report it will never make stops owing it (see
    /// [`Self::stop_unreported`]).
    pub(super) fn report_activity(&self) {
        if self.nothing_may_wake() {
            self.stop_unreported();
        }
    }

    /// Whether the session is settled and nothing may wake it, not even
    /// news of a pull request it watches or a trigger: a session that reports to its
    /// starter then works no more on what it owes it. Tells the session's
    /// clients whether it is settled, if that changed.
    pub(super) fn nothing_may_wake(&self) -> bool {
        let settled =
            self.feed.update_activity(|| self.wake_due()) == rho_protocol::SessionActivity::Settled;
        let news_may_wake = || {
            self.background
                .awaited()
                .is_some_and(|work| work.expects_outside_news())
        };
        settled && !news_may_wake()
    }

    /// Nothing may wake the session. Should it report to its starter, with
    /// its last turn having answered without a report, it will never report
    /// on its own: its job records that it stopped without a report, and
    /// its starter is told, now if loaded, else as it loads. The job
    /// records the stop only while no turn is under way, under the lock a
    /// turn starts under, so a turn that starts meanwhile wins and nothing
    /// is told (see `jobs::JobRegistry::stop_unreported`).
    fn stop_unreported(&self) {
        if self.peer_wake.reports_to().is_none() {
            return;
        }
        self.peer_wake.tell_stopped(
            self.feed.name(),
            || self.jobs.stop_unreported(&self.job),
            |starter| self.receipt(Delivered::Stopped { starter }),
        );
        // A starter on another machine hears through its outbox (see
        // `remote_notices`).
        self.hand_over_remote();
    }

    /// The daemon will not wake the session for the result its work holds
    /// (see `idle_wake`): it settles, and its clients hear so at once.
    pub(super) fn give_up_waking(&self) {
        self.mark_wake_given_up();
        self.report_activity();
    }

    /// As [`Self::give_up_waking`], for a caller whose turn's end reports
    /// the session's activity next, as a T3 watcher that could not be
    /// armed does (see `turn_wake`). Call before that end is reported.
    pub(super) fn mark_wake_given_up(&self) {
        self.wake_gave_up.store(true, Ordering::Relaxed);
    }

    /// A client asked that the session's results wait for its next turn
    /// ([`rho_protocol::SESSION_BACKGROUND_HOLD`]): the daemon starts no
    /// turn to deliver them meanwhile, and its background work, running or
    /// ended, keeps it neither loaded nor an upgrade waiting (see `unload`)
    /// nor from settling, which its clients hear at once.
    pub(super) fn hold_wake(&self) {
        // Under the turn lock, which a delivery turn reads the hold under
        // and every turn clears it under as it starts: a delivery turn
        // either never starts, or started already and leaves the hold set
        // for its end, so cancelling it delivers nothing either.
        let turn = self.turn();
        self.hold_wake_under(&turn);
        drop(turn);
        self.give_up_waking();
    }

    /// As [`Self::hold_wake`], for a caller that holds the turn lock, its
    /// guard's slot passed as proof, and gives up waking the session itself
    /// once it lets go.
    pub(super) fn hold_wake_under(&self, _turn: &TurnSlot) {
        self.wake_held.store(true, Ordering::Relaxed);
        self.background.set_held(true);
    }

    /// Whether the session's results wait for its next turn (see
    /// [`Self::hold_wake`] and [`Self::hold_wake_for_prompt`]).
    pub(super) fn wake_held(&self) -> bool {
        self.wake_held.load(Ordering::Relaxed) || self.wake_held_for_prompt.load(Ordering::Relaxed)
    }

    /// The prompt that reopens the session starts its turn next, which
    /// takes the session's results at its first boundary, so the daemon
    /// starts no turn to deliver them meanwhile, which would leave that
    /// prompt `SessionBusy`. Its turn starting clears the hold; a prompt
    /// that starts none gives it back ([`Self::release_wake_for_prompt`]).
    /// Call before the session's idle watcher starts.
    pub(super) fn hold_wake_for_prompt(&self) {
        self.wake_held_for_prompt.store(true, Ordering::Relaxed);
    }

    /// The prompt that reopened the session starts no turn after all: the
    /// daemon delivers its results as it would have, if it held them for
    /// that prompt.
    pub(super) fn release_wake_for_prompt(&self) {
        if self.wake_held_for_prompt.swap(false, Ordering::Relaxed) {
            if let Some(wake) = &self.idle_wake {
                wake.look_again();
            }
        }
    }

    /// Whether the daemon or the session's host gave up waking the session
    /// for the result its work holds (see [`Self::give_up_waking`]), until
    /// a turn starts.
    pub(super) fn wake_given_up(&self) -> bool {
        self.wake_gave_up.load(Ordering::Relaxed)
    }

    /// The turn that would take the session's results was refused, as by a
    /// broken hook of the bot's chat. The session stays active, as another
    /// try may follow, but nothing says that one does.
    pub(super) fn refuse_wake(&self) {
        self.wake_refused.store(true, Ordering::Relaxed);
    }

    /// Whether the daemon starts a turn for a result the session's work
    /// holds. False where the session's host does, as the daemon can't tell
    /// whether that turn ever comes.
    pub(super) fn daemon_will_wake(&self) -> bool {
        self.background.wait() == BackgroundWait::HostTurns
            && !self.wake_given_up()
            && !self.wake_refused.load(Ordering::Relaxed)
    }

    /// A turn starts and takes the session's results, so whatever gave up
    /// waking the session for them, or held them, looks again once it ends.
    /// Call under the turn lock as the turn starts, before its activity is
    /// reported.
    pub(super) fn rearm_wake(&self) {
        self.wake_gave_up.store(false, Ordering::Relaxed);
        self.wake_refused.store(false, Ordering::Relaxed);
        self.wake_held.store(false, Ordering::Relaxed);
        self.wake_held_for_prompt.store(false, Ordering::Relaxed);
        self.background.set_held(false);
    }

    /// Whether the daemon or the session's host will start a turn for work
    /// the session waits on.
    fn wake_due(&self) -> bool {
        !self.wake_given_up()
            && self
                .background
                .awaited()
                .is_some_and(|work| work.outstanding())
    }
}

#[cfg(test)]
#[path = "settle_tests.rs"]
mod tests;
