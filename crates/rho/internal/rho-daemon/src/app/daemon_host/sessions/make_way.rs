//! A switch to another runtime applies between turns, but a turn may wait
//! minutes to send a request again after its provider refused it, as one out
//! of usage does, which is often why the person switches. So the switch ends
//! such a wait, and the turn goes on in one the daemon starts, as one a
//! restart cut short does (see `restart_resume`): on the new runtime, which
//! gets the prompt if the old model never answered it, or on rho's loop when
//! the switch is refused or fails. A turn with a request or a tool in flight
//! runs first. A switch already known to be refused is answered instead, and
//! the turn waits on.
//!
//! The turn ends interrupted, and its job says in the same write that it
//! goes on, so a daemon that ends before it did leaves it to the next one.
//! What it owes other sessions passes to the turn that continues it. One the
//! daemon could not continue, as a client's that takes no turns of the
//! daemon's or one with a time limit, is waited for. A client that stops the
//! session during the switch stops the turn for good.

use std::{sync::Arc, time::Duration};

use rho_protocol::{ModelRef, RpcError, TurnId, TurnOutcome};
use tokio::{sync::watch, time::Instant};

use super::{peer_wake::Ended, turn_slot::TurnKind, LoadedSession, Sessions};
use crate::app::daemon_host::{
    jobs::{StarterNotice, TurnEnd, WordChange},
    runtimes,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::app::session_runtime::CancelCause;

/// Until when a session's turn waits to send a request again. Nothing tells
/// of the wait's end, so one past its time counts as a request in flight.
#[derive(Default)]
pub(super) struct RetryWait(watch::Sender<Option<Instant>>);

impl RetryWait {
    /// The turn under way waits `wait` from now.
    pub(super) fn began(&self, wait: Duration) {
        self.0.send_replace(Some(Instant::now() + wait));
    }

    /// The turn ended.
    pub(super) fn over(&self) {
        self.0.send_replace(None);
    }

    fn waits(&self) -> bool {
        self.0.borrow().is_some_and(|until| Instant::now() < until)
    }
}

impl LoadedSession {
    /// Whether a switch ended the turn under way for it to go on after it.
    pub(super) fn makes_way(&self) -> bool {
        let turn = self.turn();
        turn.makes_way.is_some() && turn.makes_way == turn.active && !turn.stopped
    }

    /// What the turn that ended as `end` with `outcome` tells the session
    /// that started it, and what its job keeps of that. Only a turn that made
    /// way ends interrupted with an outcome. It tells nothing: its job keeps
    /// what it owes, for the turn that continues it to carry (see
    /// [`Sessions::carry_owed`]), and the reports it made. Call under the
    /// turn lock.
    pub(super) fn tells_at_end(
        &self,
        end: &TurnEnd,
        outcome: Option<&TurnOutcome>,
    ) -> (Ended, StarterNotice) {
        let wake = &self.peer_wake;
        if *end != TurnEnd::Interrupted || outcome.is_none() {
            let told = wake.ended(end, outcome, self.jobs.word_of(&self.job).as_ref());
            let notice = told.notice();
            return (told, notice);
        }
        wake.links.owed().take();
        wake.links.prompter().take();
        let reports = wake
            .report
            .as_ref()
            .map(|report| report.take(/*answer*/ None));
        let told = Ended {
            reports: reports.unwrap_or_default(),
            end: None,
            owed: None,
            word: WordChange::Keep,
        };
        (told, StarterNotice::GoesOn)
    }
}

/// A change's part in having `session`'s turn make way: dropped, it has the
/// turn it ended go on where the change left the session.
pub(super) struct MakesWay<'a> {
    sessions: &'a Sessions,
    session: &'a Arc<LoadedSession>,
    /// The turn it ended.
    ended: Option<TurnId>,
}

impl<'a> MakesWay<'a> {
    pub(super) fn of(sessions: &'a Sessions, session: &'a Arc<LoadedSession>) -> Self {
        Self {
            sessions,
            session,
            ended: None,
        }
    }

    /// Ends the turn under way once it only waits to retry, for a change
    /// that switches to `model`, whose hold keeps other turns from starting;
    /// nothing for one that does not switch. Poll it while the change waits
    /// for the session's runtime. It ends only with why the switch is refused
    /// while the turn waits so, which can take minutes.
    pub(super) async fn ends_retry_waits(&mut self, model: Option<&ModelRef>) -> RpcError {
        let mut waits = self.session.retry_wait.0.subscribe();
        if let Some(to) = model.map(runtimes::model_runtime) {
            loop {
                waits.borrow_and_update();
                match self.end_retry_wait(to) {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(refused) => return refused,
                }
                // The session holds the sender, so the wait never fails.
                if waits.changed().await.is_err() {
                    break;
                }
            }
        }
        std::future::pending().await
    }

    /// Ends the turn under way if it only waits to retry and can go on, and
    /// says whether it did, unless something known by now refuses the switch
    /// to `to`.
    fn end_retry_wait(&mut self, to: AgentRuntime) -> Result<bool, RpcError> {
        let session = self.session;
        if !session.retry_wait.waits() {
            return Ok(false);
        }
        self.sessions.may_switch(session, to)?;
        let mut turn = session.turn();
        let Some(active) = turn.active.clone() else {
            return Ok(false);
        };
        // Read again under the lock its end is recorded under.
        if turn.stopped
            || turn.kind != TurnKind::Prompt
            || !session.retry_wait.waits()
            || !self.sessions.jobs.turn_may_go_on(&session.job)
        {
            return Ok(false);
        }
        // Before the turn ends, so nothing takes it for one that stays so.
        self.sessions.restart_resumes.cut_by_switch(&session.id);
        turn.makes_way = Some(active.clone());
        session.cancel_turn_for(&turn, CancelCause::Stopped);
        self.ended = Some(active);
        Ok(true)
    }
}

impl Drop for MakesWay<'_> {
    fn drop(&mut self) {
        let Self {
            sessions,
            session,
            ended,
        } = self;
        let Some(ended) = ended else {
            // One a restart cut short that came to go on meanwhile waited.
            let waits = sessions.restart_resumes.waits(&session.id);
            if waits && session.feed.followed() && !sessions.stopping.is_cancelled() {
                sessions.go_on_interrupted(session);
            }
            return;
        };
        // The next daemon continues it, if this one restarts; and the
        // reopened session may have by now, for a result that waited.
        if sessions.stopping.is_cancelled() || !sessions.restart_resumes.waits(&session.id) {
            return;
        }
        let interrupted = sessions.jobs.interrupted_turn(&session.job).as_ref() == Some(ended);
        if interrupted && !session.turn().stopped {
            let loaded = sessions.loaded().get(&session.id).cloned();
            // One that did not reopen goes on as a client attaches.
            if let Some(loaded) = loaded {
                sessions.go_on_interrupted(&loaded);
            }
            return;
        }
        sessions.restart_resumes.take(&session.id);
        if interrupted {
            sessions.jobs.stays_interrupted(&session.job);
            sessions.tell_starter_it_stays(&session.job);
        }
        session.look_at_queue();
    }
}
