//! Continuing the session turns a restart in place interrupted (`rho daemon
//! restart`, or an upgrade's re-execution).
//!
//! The restarting daemon marks the job of each session whose turn its stop
//! interrupts, if the turn may be continued (see `jobs`): only a turn that
//! began, with no time limit, of a session whose client takes the turns the
//! daemon starts (`idle_wake: turn`, see [`super::idle_wake`]), as its setup
//! records. One the stop cut short before it saved its prompt has nothing
//! to continue: a prompt still waiting for its turn to begin is refused as
//! stopping, which a client such as the TUI sends again to the restarted
//! daemon. A prompt answered before its turn began, as one queued for
//! capacity or waiting on a handoff (`DaemonView::accept`), waits in the
//! session's `queue`, which the restarted daemon runs on. A continuing turn counts as begun from its start,
//! since it carries on the interrupted turn's work. The turn that
//! continues it is one the daemon starts, with no limit, so a session
//! opened to take no such turns, as `rho run --detach`'s is, or a turn
//! that had a limit, stays interrupted. The next daemon
//! takes the marks as it starts, and every daemon start clears them, so a
//! turn is continued at most once and only right after the restart that
//! cut it short: a stop, a crash, a signal, or a client's cancel never
//! continues one. A session session control opened has no client to
//! attach, so its turn stays interrupted, even one the daemon takes turns
//! for since it reports to its starter; the session that started that
//! turn is told so (see `peer_wake`). A turn of a session a prompt
//! reopened, with the setup of a client that had closed it, stays interrupted
//! too, unless a client followed the session as the turn started. A
//! continuing turn tells each session the interrupted one owed its end, the
//! one that started it and one whose message joined it, as that turn would
//! have.
//!
//! A session's idle watcher, which starts as the attach adds the session,
//! can find a result waiting before the attach takes the turn lock, such as
//! a notice of a turn this session started that the restart interrupted.
//! It then starts the continuing turn in the attach's place (see
//! `idle_wake`), which takes that result at its first boundary, so neither
//! is lost to the other.
//!
//! The restarted daemon continues a session's turn once a client attaches
//! to the session, rather than reopening the session for it: only a
//! client's request brings the environment the session ran in, credentials
//! among them (#1659, #1779), and its MCP servers, and neither ever reaches
//! disk. So the continuing turn runs in the environment of the client whose
//! attach reopened the session, which must take the daemon's turns too.
//! Should pull request news open the session first (see `unattended`), its
//! idle watcher continues the turn as above, in what that opened it with. The
//! TUI attaches again on its own once told the daemon is restarting. A turn
//! that starts first, such as a prompt's, takes the continuing turn's place.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{MessageOrigin, RhoNotice};
use rho_sdk::{SessionId, UserInput};

use super::{
    hold::Hold,
    queue::CutOff,
    start::{Entered, StartedTurn},
    DaemonTurn, LoadedSession, OpenWith, Sessions, TurnSlot, TurnTask,
};
use crate::app::daemon_host::jobs::{JobId, RestartWork, SessionJob};
use rho_sessions::app::{
    session_events::{RESUME_NOTE, RESUME_NOTICE, SWITCH_NOTE, SWITCH_NOTICE},
    session_runtime::{Turn, TurnStart},
};

/// The sessions whose interrupted turn waits to go on, and what cut it short:
/// the restart that ran this daemon, whose sessions wait for a client to
/// attach, or a switch to another runtime (see [`super::make_way`]).
#[derive(Default)]
pub(super) struct RestartResumes {
    sessions: Mutex<HashMap<SessionId, CutBy>>,
    starters: Mutex<HashMap<SessionId, Vec<JobId>>>,
}

/// What cut a turn that goes on short.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CutBy {
    Restart,
    Switch,
}

impl RestartResumes {
    pub(super) fn take_starters(&self) -> HashMap<SessionId, Vec<JobId>> {
        std::mem::take(&mut *self.starters.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// What cut `session`'s turn short, if it waited to continue; it waits
    /// no more.
    pub(super) fn take(&self, session: &SessionId) -> Option<CutBy> {
        self.lock().remove(session)
    }

    /// `session`'s turn, which a switch is about to cut short, waits to
    /// continue.
    pub(super) fn cut_by_switch(&self, session: &SessionId) {
        self.lock().insert(session.clone(), CutBy::Switch);
    }

    /// Whether `session`'s interrupted turn still waits to continue.
    pub(super) fn waits(&self, session: &SessionId) -> bool {
        self.lock().contains_key(session)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<SessionId, CutBy>> {
        // Only inserted into and removed from whole.
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Sessions {
    /// Whether the interrupted turn continues on its own, either as a
    /// resumed turn or by running its queued message again.
    pub(super) fn goes_on(&self, id: &SessionId) -> bool {
        self.restart_resumes.waits(id) || self.queues.cut_off(id) == Some(CutOff::RunsOn)
    }

    pub(in crate::app::daemon_host) fn recover_restart(&self, work: RestartWork) {
        *self
            .restart_resumes
            .starters
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = work.starters;
        self.resume_after_restart(work.resume);
    }

    /// Continues the turns of `sessions`, which the restart that ran this
    /// daemon interrupted, as clients attach to them. Call once, as the
    /// daemon starts.
    pub(in crate::app::daemon_host) fn resume_after_restart(&self, sessions: Vec<SessionId>) {
        if sessions.is_empty() {
            return;
        }
        tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::restart_resume",
            sessions = sessions.len(),
            "the restart interrupted turns; each continues once a client attaches to its session"
        );
        let cut = sessions.into_iter().map(|id| (id, CutBy::Restart));
        self.restart_resumes.lock().extend(cut);
    }

    /// Starts the turn that continues `session`'s interrupted one, if it
    /// waits to and the session's client takes turns the daemon starts, in
    /// the environment and under the grant the attach that reopened the
    /// session brought. `turn` is the session's turn lock, held. The caller
    /// runs the turn it returns, as what comes with it, in a
    /// [`super::TurnTask`], at once.
    pub(super) fn resume_interrupted(
        &self,
        session: &LoadedSession,
        turn: &mut TurnSlot,
    ) -> Option<(StartedTurn, DaemonTurn)> {
        // It waits on, in the bot's chat (see `bot_hooks`), or for the
        // switch under way that cut it short.
        if session.chat_misses().is_some() || Hold::admits_turn(turn.hold).is_err() {
            return None;
        }
        // Stopped since it was cut short, as during the switch that did it.
        if turn.stopped {
            self.stays_cut(&session.id);
            return None;
        }
        // The first attach decides: the session's settings do not change
        // while it stays loaded, so a later one would decide the same.
        let cut_by = self.restart_resumes.take(&session.id)?;
        let started = self.continue_interrupted(session, turn);
        if started.is_none() {
            session.hand_over_remote();
            self.tell_starter_it_stays(&session.job);
        }
        Some((started?, resume_turn(cut_by)))
    }

    /// Has the interrupted turn of session `id`, which a client stopped,
    /// stay so, if it waits to go on.
    pub(super) fn stays_cut(&self, id: &SessionId) {
        if self.restart_resumes.take(id).is_none() {
            return;
        }
        if let SessionJob::Last(job) = self.jobs.session_job(id) {
            self.jobs.stays_interrupted(&job.id);
            self.tell_starter_it_stays(&job.id);
        }
    }

    /// Has `session`'s interrupted turn go on now, if one waits to.
    pub(super) fn go_on_interrupted(&self, session: &Arc<LoadedSession>) {
        let resumed = session
            .enter()
            .and_then(|mut turn| self.resume_interrupted(session, &mut turn));
        if let Some((turn, resume)) = resumed {
            TurnTask {
                session: Arc::clone(session),
                turn,
                stopping: self.stopping.clone(),
                pull_requests: self.pull_requests.at_turn_end(),
            }
            .spawn_daemon(resume);
        } else {
            // It waited while that turn might continue.
            session.look_at_queue();
        }
    }

    /// [`Self::resume_interrupted`], once it took `session`'s mark.
    fn continue_interrupted(
        &self,
        session: &LoadedSession,
        turn: &mut TurnSlot,
    ) -> Option<StartedTurn> {
        let skipped = |reason: &str| {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::restart_resume",
                session = %session.id,
                job = %session.job,
                reason,
                "not continuing the turn the restart interrupted"
            );
        };
        if session.idle_wake.is_none() {
            skipped("the client that reopened the session takes no turns the daemon starts");
            return None;
        }
        let Some(grant) = self.jobs.grant_of(&session.job) else {
            skipped("the session's job is not recorded");
            return None;
        };
        // The interrupted turn's, read before the continuing turn replaces it.
        let owed = self.jobs.owed_of(&session.job);
        let prompted_by = self.jobs.prompted_by(&session.job);
        let interrupted = self.jobs.interrupted_turn(&session.job);
        let with = OpenWith::of_open(session, grant);
        match self.start_turn(
            session,
            turn,
            &with,
            /*message*/ None,
            /*limit*/ None,
            prompted_by,
        ) {
            Ok(Entered::Started(started)) => {
                for (owed_as, to) in owed {
                    self.carry_owed(session, &started.id, owed_as, to);
                }
                if let Some(interrupted) = interrupted {
                    self.triggers.continued(&interrupted);
                }
                // It carries on work the interrupted turn began, so a second
                // restart that cuts it short before it begins its own still
                // leaves that work to continue. It names no key, so no prompt
                // sent again reads it as one that ran.
                self.jobs
                    .turn_began(&session.job, &started.id, /*message*/ None);
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::restart_resume",
                    session = %session.id,
                    job = %session.job,
                    turn = %started.id,
                    "continuing the turn the restart interrupted"
                );
                Some(started)
            }
            // None comes of a turn that names no key in a session that
            // takes the daemon's turns, which never runs a wake wait.
            Ok(Entered::SentAgain(_) | Entered::Queued { .. } | Entered::BehindWakeWait) => None,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::restart_resume",
                    session = %session.id,
                    job = %session.job,
                    %error,
                    "could not continue the turn the restart interrupted"
                );
                None
            }
        }
    }
}

impl Sessions {
    /// Tells the sessions that wait for the end of job `job`'s interrupted
    /// turn, which does not go on by itself after all, that it stays so, if
    /// they are loaded: they were told nothing as they loaded, since the turn
    /// was to go on then (see `peer_wake`). One that loads later is told as
    /// it loads. One on another machine is handed the end now, as the stop
    /// that interrupted the turn left it (see `remote_notices`).
    pub(super) fn tell_starter_it_stays(&self, job: &JobId) {
        self.hand_over_end(job);
        for (_, to) in self.jobs.owed_of(job) {
            let loaded = self.loaded_at(&to);
            let inbox = loaded.as_ref().and_then(|to| to.peer_wake.inbox());
            if let Some(inbox) = inbox {
                if let Some(untold) = self.jobs.untold_end(job, &to) {
                    self.tell_untold(inbox, &to, untold);
                }
            }
        }
    }
}

/// The daemon turn that continues one `cut_by` interrupted: a note for the
/// model, saved as rho's, and a notice for clients.
fn resume_turn(cut_by: CutBy) -> DaemonTurn {
    let (note, notice, origin) = match cut_by {
        CutBy::Restart => (RESUME_NOTE, RESUME_NOTICE, RhoNotice::Restart),
        CutBy::Switch => (SWITCH_NOTE, SWITCH_NOTICE, RhoNotice::Notification),
    };
    let note = UserInput::text(note);
    DaemonTurn {
        start: TurnStart::Prompt(Turn {
            display: note.clone(),
            model: note,
            calls: Vec::new(),
            origin: Some(MessageOrigin::rho(origin)),
            about: None,
        }),
        notice: Some(notice.to_owned()),
    }
}
