//! Tells a session of the turns it starts in other sessions through session
//! control (the `sessions` tool's `new` and `prompt`): such a turn that
//! ends, or asks a question, leaves a notice in the starter's `PeerInbox`
//! (see `app::peer_sessions`, which says what the inbox keeps and forgets).
//! The starter's turn under way takes it at its next boundary; an idle
//! starter is woken by a turn the daemon starts for it (see `idle_wake`), as
//! for its finished background work, with no client attached.
//!
//! Only a session the daemon takes turns for has an inbox, one opened with
//! `idle_wake: turn` or started as an agent that reports to its starter
//! (see `open`): no other would be woken to take a notice. Its `sessions`
//! tool registers each prompt before it sends it, under the idempotency key
//! the prompt carries, and a turn owes a notice only when its prompt's key
//! claims a registration as the turn starts (see [`Sessions::owe_for_turn`]).
//! So a turn tells the
//! session whose call started it, and nobody else: a turn a person, another
//! caller, or the daemon starts tells nobody, and neither does one a caller
//! without an inbox starts. Every turn start forgets what the last turn
//! owed. A prompt whose turn ends before it began reports that end itself,
//! and tells nobody. A prompt that joined a running turn has that turn owe
//! its sender the notice too (see [`Sessions::owe_for_joined`]). A turn that
//! owes a notice keeps its starter loaded and active (see `unload` and
//! `settle`), so the notice finds it.
//!
//! A session started as an agent that reports to its starter (see
//! `app::starter_report`) is the exception: every turn of it owes its
//! starter, whoever started the turn. A turn another session's prompt
//! started owes that session the notice of its end too, as any session's
//! turn owes the session that prompted it, but never as a report (see
//! `PeerWake::prompter`, and `jobs::OwedAs`, which keeps it on the turn's
//! job); one its starter's prompt started owes only the starter, once. A
//! turn tells its starter each report it made as it ends, however it ends,
//! and one that answered tells nothing else. Should it have made none, the
//! notice stays owed between turns, keeping the starter active, and is told
//! as the session stopping without a report should it settle with nothing
//! left to wake it (see `LoadedSession::stop_unreported`). A turn that ended any other way
//! tells as it ended, since the session could not report. What such a
//! session owes between turns is on its job (`jobs::OwedWord`), so a
//! restart keeps it. So is each report (`jobs::KeptReport`), apart from the
//! turn that made it and before that turn's end is recorded, until the
//! starter took it: neither a later turn of the session, nor its unload or
//! a restart, loses or changes one.
//!
//! The notice lives in the daemon's memory, so the turn's job also records
//! whom it owes one, until a turn of the starter took it (see
//! `peer_sessions::Receipt`). A turn the daemon's end interrupts, as a
//! restart's does, ends with its notice untold, since the daemon delivers
//! nothing while it stops; so does a turn that continues it and ends
//! before its starter loads, and a notice the starter unloaded before
//! taking. Each tells the starter as a client that takes the daemon's
//! turns loads it, as rho-ui and the TUI do as they show it (see
//! [`Sessions::tell_untold_ends`]), until a turn of it takes the notice:
//! exactly one notice delivered of each such turn, unless the daemon dies
//! right after the starter took one. That it took it is saved without a turn
//! waiting for it, so the next daemon may tell that notice again. No restart
//! continues the turn of a session `sessions new` opened, which no client
//! attaches to continue, even one the daemon takes turns for (see
//! `restart_resume`): its starter decides whether to prompt it again.
//!
//! Of what a turn waits for, only questions the starter may answer are
//! told, as each opens and never again: only a person can answer an
//! approval, or a question for the user alone, as an MCP server's
//! elicitation is, and the person's client shows it. Nor is a starter that
//! may not answer told of any question: one that did not start the asking
//! session, or may not act on sessions (`JobRegistry::may_answer`). It
//! hears only of the turn's end. A question told is held by the starter
//! (`held_by`) as it opens, so clients show it as asking the starter rather
//! than needing the user, until a turn of the starter ends or the starter
//! is gone: then each such question still open moves on (see
//! `held_questions`). A question's notice stays until a turn takes it,
//! though the question may close first; the notice says it may have been
//! answered.
//!
//! The starter is told even while its turn waits on the same session with
//! `sessions wait`: that wait runs on a connection of its own, which the
//! daemon cannot tell from another caller's.

use std::{
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use rho_protocol::{self as wire, IdempotencyKey};
use rho_sdk::SessionId;

use super::{
    super::jobs::{
        Delivered, JobId, JobRegistry, KeptReport, OwedAs, OwedWord, Owing, StarterNotice, TurnEnd,
        TurnEnding, UntoldEnd, UntoldReport, WordChange,
    },
    held_questions::Kept,
    LoadedSession, Sessions,
};
use crate::app::{
    mesh::addressed::Addressed,
    peer_sessions::{Expectation, PeerInbox, PeerTurnEnd, Receipt, Stop},
    session_runtime::SessionRuntime,
    starter_report::{Report, ReportKind, StarterReport},
};

/// A loaded session's part in telling sessions of the turns they started.
pub(super) struct PeerWake {
    /// The session this is part of, as the questions it holds name it.
    owner: wire::SessionId,
    /// Where notices of the turns this session starts arrive, when its
    /// client asked for daemon turns.
    inbox: Option<PeerInbox>,
    /// What the turn under way owes the session whose call started it, or,
    /// for a session that reports to its starter, what it owes its starter
    /// between turns, once a turn ended without a report.
    owed: Mutex<Option<Owed>>,
    /// What the turn under way of a session that reports to its starter
    /// owes the session whose call started it, when that is not its
    /// starter: the notice of its end, as any session's turn owes the
    /// session that prompted it. Or what a turn owes a second session,
    /// whose message joined it (see [`Sessions::owe_for_joined`]).
    prompter: Mutex<Option<Owed>>,
    /// The sessions whose messages started or joined the turn under way
    /// through session control: the turn heard from each (see
    /// [`Self::heard_from`]).
    prompted_by: Mutex<Vec<Addressed>>,
    /// The questions this session was given since its last turn ended, by
    /// sessions it started or passed up to it (see `held_questions`).
    held: Mutex<Vec<Holding>>,
    /// Where the session's turns mark their reports, when it reports to the
    /// session that started it. What it owes that session between turns is
    /// on its job ([`super::super::jobs::OwedWord`]).
    report: Option<StarterReport>,
}

/// Questions of the session `asking` that a session holds (see
/// [`PeerWake::hold_questions`]).
struct Holding {
    asking: Weak<LoadedSession>,
    requests: Vec<wire::InputRequestId>,
}

/// A notice the session owes, and the session it goes to (see
/// [`PeerWake::owed`]).
pub(super) struct Owed {
    notice: Expectation,
    starter: Addressed,
    session: Weak<LoadedSession>,
}

/// What a turn that ended tells the session that started it, and does to
/// what the session owes it (see [`PeerWake::ended`]).
pub(super) struct Ended {
    /// The reports the turn made, oldest first.
    pub(super) reports: Vec<Report>,
    /// How the turn ended, if it tells that: a turn of a session that
    /// reports to its starter that answered tells its reports alone, unless
    /// a content filter stopped it before it reported.
    pub(super) end: Option<PeerTurnEnd>,
    /// Where to tell them, when the session that started the turn is loaded
    /// to hear; else the turn's job keeps them for its next load. Also
    /// `None` should the session still owe its starter a report: it owes it
    /// between turns now, which keeps the starter's notice owed (see
    /// `Word::Unreported`).
    pub(super) owed: Option<Owed>,
    /// What the end does to the word the session owes its starter.
    pub(super) word: WordChange,
}

impl Ended {
    /// What the turn's job keeps of its end for the session that started it.
    pub(super) fn notice(&self) -> StarterNotice {
        match self.end {
            Some(_) => StarterNotice::Owed,
            None => StarterNotice::Nothing,
        }
    }
}

impl Owed {
    /// The session whose call started the turn.
    pub(super) fn starter(&self) -> &Addressed {
        &self.starter
    }

    /// Tells the starter that the turn ended as `end`; `receipt` runs once
    /// it is delivered.
    pub(super) fn tell_ended(self, name: Option<String>, end: PeerTurnEnd, receipt: Receipt) {
        self.notice.tell_ended(name, end, receipt);
    }

    /// Tells the starter the report `untold`; `receipt` runs once it is
    /// delivered.
    fn tell_report(&self, untold: UntoldReport, receipt: Receipt) {
        self.notice
            .tell_report(untold.title, untold.report, receipt);
    }

    /// Tells the starter of the questions `asked`, each a request and what
    /// it asks, naming the asking session `name`.
    pub(super) fn tell_questions(
        &self,
        name: Option<String>,
        asked: Vec<(wire::InputRequestId, String)>,
    ) {
        for (request, ask) in asked {
            self.notice.tell_waiting(name.clone(), request, ask);
        }
    }

    /// Notes that `asking` told the starter of its questions `requests`,
    /// which move on once a turn of the starter ends (see
    /// `held_questions`).
    pub(super) fn note_told(
        &self,
        asking: &Arc<LoadedSession>,
        requests: impl IntoIterator<Item = wire::InputRequestId>,
    ) {
        if let Some(starter) = self.session.upgrade() {
            starter.peer_wake.hold_questions(asking, requests);
        }
    }
}

impl PeerWake {
    /// The part of session `owner`, whose runtime is `runtime`.
    pub(super) fn of(owner: &SessionId, runtime: &SessionRuntime) -> Self {
        Self::new(
            owner,
            runtime.peer_sessions().cloned(),
            runtime.starter_report().cloned(),
        )
    }

    /// For session `owner`, which hears of the turns it starts in `inbox`,
    /// when the daemon wakes it for them, and whose turns mark their
    /// reports in `report`, when it reports to its starter; its turns tell
    /// the session that started them either way.
    pub(super) fn new(
        owner: &SessionId,
        inbox: Option<PeerInbox>,
        report: Option<StarterReport>,
    ) -> Self {
        Self {
            owner: wire::SessionId::new(owner.as_str()),
            inbox,
            owed: Mutex::new(None),
            prompter: Mutex::new(None),
            prompted_by: Mutex::new(Vec::new()),
            held: Mutex::new(Vec::new()),
            report,
        }
    }

    /// The session this is part of, as the questions it holds name it.
    pub(super) fn owner(&self) -> &wire::SessionId {
        &self.owner
    }

    fn held(&self) -> MutexGuard<'_, Vec<Holding>> {
        // Only ever pushed to, extended, or taken whole.
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that this session holds the questions `requests` of `asking`.
    pub(super) fn hold_questions(
        &self,
        asking: &Arc<LoadedSession>,
        requests: impl IntoIterator<Item = wire::InputRequestId>,
    ) {
        let mut held = self.held();
        let asking = Arc::downgrade(asking);
        match held.iter_mut().find(|held| held.asking.ptr_eq(&asking)) {
            Some(holding) => holding.requests.extend(requests),
            None => held.push(Holding {
                asking,
                requests: requests.into_iter().collect(),
            }),
        }
    }

    /// The questions this session holds, of sessions still loaded, which
    /// it holds no more of: a turn of this session ended (see
    /// `held_questions`).
    pub(super) fn take_held_questions(
        &self,
    ) -> Vec<(Arc<LoadedSession>, Vec<wire::InputRequestId>)> {
        std::mem::take(&mut *self.held())
            .into_iter()
            .filter_map(|held| Some((held.asking.upgrade()?, held.requests)))
            .collect()
    }

    /// The session that started this one, while it is loaded and this
    /// session reports to it and owes it word: where the questions it
    /// leaves unanswered go up (see `held_questions`). Read it before the
    /// turn's end takes what the turn owes.
    pub(super) fn report_target(&self) -> Option<Arc<LoadedSession>> {
        self.report.as_ref()?;
        self.owed().as_ref()?.session.upgrade()
    }

    pub(super) fn inbox(&self) -> Option<&PeerInbox> {
        self.inbox.as_ref()
    }

    /// What the session owes its starter, if anything (see [`Owed`]). Hold
    /// it while telling the starter, so the turn cannot stop owing it in
    /// between.
    pub(super) fn owed(&self) -> MutexGuard<'_, Option<Owed>> {
        // Only ever replaced or taken whole.
        self.owed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the turn under way owes a second session (see
    /// [`Self::prompter`]).
    fn prompter(&self) -> MutexGuard<'_, Option<Owed>> {
        // Only ever replaced or taken whole.
        self.prompter.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn prompted_by(&self) -> MutexGuard<'_, Vec<Addressed>> {
        // Only ever cleared or pushed to.
        self.prompted_by
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A turn of the session began: it has heard from nobody yet. Call
    /// under the turn lock, as the turn starts.
    pub(super) fn turn_began(&self) {
        self.prompted_by().clear();
        if let Some(inbox) = &self.inbox {
            inbox.turn_began();
        }
    }

    /// A message of session `session` started the turn under way or joined
    /// it. Call under the turn lock, after [`Self::turn_began`].
    pub(super) fn heard_message_from(&self, session: Addressed) {
        let mut heard = self.prompted_by();
        if !heard.contains(&session) {
            heard.push(session);
        }
    }

    /// Whether the turn under way heard from `session`: its message started
    /// or joined the turn, or a boundary of the turn offered or delivered
    /// its notice. A prompt the turn sends `session` then replies to it (see
    /// `peer_hops`).
    pub(super) fn heard_from(&self, session: &Addressed) -> bool {
        self.prompted_by().contains(session)
            || self
                .inbox
                .as_ref()
                .is_some_and(|inbox| inbox.heard_from(session))
    }

    /// The turn under way owes nothing: it ended before it began, and its
    /// prompt's answer reports that end. Call under the turn lock.
    pub(super) fn forget(&self) {
        *self.owed() = None;
        *self.prompter() = None;
    }

    /// What the turn that just ended as `end` with `outcome` tells the
    /// session that prompted it, when the session reports to another: the
    /// notice of its end, as it ended, with no report, which only the
    /// starter reads as one. Call under the turn lock.
    pub(super) fn prompted(
        &self,
        end: &TurnEnd,
        outcome: Option<&wire::TurnOutcome>,
    ) -> Option<(Owed, PeerTurnEnd)> {
        let owed = self.prompter().take()?;
        Some((owed, turn_end(end, outcome, /*report*/ None)))
    }

    /// What the turn that ended as `end` with `outcome` tells the session
    /// that started it, and what the end does to the word the session owes
    /// it, `word` until now; tell it once the job recorded the end. A turn
    /// of a session that reports to its starter tells it the reports it
    /// made. If it answered it tells nothing else: a session that owes a
    /// report and made none owes it between turns then, its notice still
    /// owed. A turn that ended any other way tells its end after them, as
    /// one that failed once it had reported and a steer made it go on; so
    /// does an answer without a report that a content filter stopped. Call
    /// under the turn lock.
    pub(super) fn ended(
        &self,
        end: &TurnEnd,
        outcome: Option<&wire::TurnOutcome>,
        word: Option<&OwedWord>,
    ) -> Ended {
        let mut ended = self.ending(end, outcome, word, StarterReport::take);
        ended.owed = match ended.word {
            WordChange::Answered { .. } => None,
            WordChange::Keep | WordChange::Reported | WordChange::Told => self.owed().take(),
        };
        ended
    }

    /// [`Self::ended`], with the reports `read` gives for the turn's answer,
    /// and nothing `owed`: it changes nothing itself.
    fn ending(
        &self,
        end: &TurnEnd,
        outcome: Option<&wire::TurnOutcome>,
        word: Option<&OwedWord>,
        read: impl FnOnce(&StarterReport, Option<(&str, wire::AnswerStop)>) -> Vec<Report>,
    ) -> Ended {
        let peer_end = turn_end(end, outcome, /*report*/ None);
        let Some(report) = &self.report else {
            return Ended {
                reports: Vec::new(),
                end: Some(peer_end),
                owed: None,
                word: WordChange::Keep,
            };
        };
        let answer = match &peer_end {
            PeerTurnEnd::Answered { answer, stop, .. } => Some((answer.as_str(), *stop)),
            PeerTurnEnd::StepLimit { .. }
            | PeerTurnEnd::Failed { .. }
            | PeerTurnEnd::Cancelled
            | PeerTurnEnd::TimedOut { .. }
            | PeerTurnEnd::Interrupted => None,
        };
        let before_ask = report.before_ask();
        let reports = read(report, answer);
        // Whether it reported since its starter last asked it for more.
        let reported = reports.len() > before_ask;
        // An answer a content filter stopped says so itself, as a failure
        // does, rather than counting as work without a report.
        let answer = answer.filter(|(_, stop)| *stop != wire::AnswerStop::Refusal || reported);
        let word = match (reported, answer, word) {
            (true, _, _) => WordChange::Reported,
            (false, Some((answer, _)), Some(_)) => WordChange::Answered {
                answer: answer.to_owned(),
            },
            // Its end stands for the report the session could not make.
            (false, None, Some(_)) => WordChange::Told,
            // Having reported, the session owes its starter nothing more
            // until it prompts again.
            (false, _, None) => WordChange::Keep,
        };
        let end = answer.is_none().then_some(peer_end);
        Ended {
            reports,
            end,
            owed: None,
            word,
        }
    }

    /// Whether the session, between turns, still owes its starter word of
    /// its work, which keeps it loaded until it tells it (see
    /// [`Self::tell_stopped`]).
    pub(super) fn owes_word(&self) -> bool {
        self.owed().is_some()
    }

    /// The session that started this one, if this one reports to it.
    pub(super) fn reports_to(&self) -> Option<&Addressed> {
        self.report.as_ref().map(StarterReport::starter)
    }

    /// Tells the session's starter, while it is loaded to hear, that the
    /// session, `name`d, stopped without a report, should `stop` record
    /// that on its job, returning the starter and the answer its last turn
    /// ended with; the notice's receipt is `receipt`'s for that starter. A
    /// starter not loaded hears as it loads (see
    /// [`Sessions::tell_untold_ends`]). `stop` runs under the session's
    /// owed notice, which a turn that starts replaces only after its job
    /// records it started: so a stop recorded first tells the notice it
    /// stopped, and a turn that starts first leaves `stop` nothing to
    /// stop. Takes its own lock, then the job registry's in `stop`, then
    /// the starter inbox's, a leaf.
    pub(super) fn tell_stopped(
        &self,
        name: Option<String>,
        stop: impl FnOnce() -> Option<(Addressed, String)>,
        receipt: impl FnOnce(Addressed) -> Receipt,
    ) {
        let mut owed = self.owed();
        let Some((starter, answer)) = stop() else {
            return;
        };
        if let Some(Owed { notice, .. }) = owed.take() {
            notice.tell_unreported(name, answer, receipt(starter));
        }
    }
}

impl Drop for PeerWake {
    /// A holder that is gone answers nothing: each question it holds is the
    /// person's.
    fn drop(&mut self) {
        for (asking, requests) in self.take_held_questions() {
            asking.give_held(
                &requests,
                Some(&self.owner),
                /*to*/ None,
                Kept::InMemory,
            );
        }
    }
}

impl Sessions {
    /// Makes `session`'s turn `turn`, which a prompt naming `key` (if any)
    /// just started, owe what it tells to the session it tells, and records
    /// so on the turn's job, so a starter not loaded to hear is told of the
    /// turn's end as it loads. A turn owes the session that registered the
    /// prompt, if one did; but every turn of a session that reports to its
    /// starter owes its starter, whoever started it, so the starter hears
    /// what the session reports from a turn the daemon started too. Such a
    /// turn that another session's prompt started owes that session the
    /// notice of its end as well, once: the starter's claim is the report.
    /// Call under `session`'s turn lock, as the turn starts.
    pub(super) fn owe_for_turn(
        &self,
        session: &LoadedSession,
        turn: &wire::TurnId,
        key: Option<&IdempotencyKey>,
    ) {
        let key = key.filter(|key| PeerInbox::may_claim(key));
        let address = session.address();
        // The turn lock comes before `loaded`, never after.
        let loaded = self.loaded();
        let mut claimed = key.and_then(|key| {
            loaded.values().find_map(|loaded| {
                let notice = loaded.peer_wake.inbox()?.claim(&address, key)?;
                Some(Owed {
                    notice,
                    starter: loaded.address(),
                    session: Arc::downgrade(loaded),
                })
            })
        });
        let mut prompter = None;
        let starter = match &session.peer_wake.report {
            Some(report) => {
                let starter = report.starter();
                match claimed.take() {
                    // Its starter asks more of it: it owes a report.
                    Some(owed) if owed.starter == *starter => {
                        self.jobs.owe_word(&session.job, starter);
                    }
                    other => prompter = other,
                }
                let starter_loaded = starter.local().and_then(|starter| loaded.get(starter));
                claimed = starter_loaded.and_then(|loaded| {
                    Some(Owed {
                        notice: loaded.peer_wake.inbox()?.expect(address.clone()),
                        starter: starter.clone(),
                        session: Arc::downgrade(loaded),
                    })
                });
                Some(starter.clone())
            }
            None => claimed.as_ref().map(|owed| owed.starter.clone()),
        };
        drop(loaded);
        if let Some(starter) = &starter {
            self.jobs.owe_starter(&session.job, turn, starter);
        }
        if let Some(prompter) = &prompter {
            self.jobs
                .owe_prompter(&session.job, turn, &prompter.starter);
        }
        // Replaced whole, so a reporting session's starter is owed
        // throughout; any other turn owes nothing but what it claimed.
        *session.peer_wake.owed() = claimed;
        *session.peer_wake.prompter() = prompter;
    }

    /// Makes `session`'s running turn `turn`, which a message of `sender`
    /// naming `key` just joined, tell `sender` of its end, once, if `sender`
    /// registered the message and is loaded to hear. A turn tells two
    /// sessions at most: it leaves the registration of a third in place,
    /// which so knows that it hears nothing. When `session` reports to
    /// `sender`, `sender` just asked more of it: it owes a report. Call
    /// under `session`'s turn lock.
    pub(super) fn owe_for_joined(
        &self,
        session: &LoadedSession,
        turn: &wire::TurnId,
        sender: &Addressed,
        key: &IdempotencyKey,
    ) {
        let loaded = sender
            .local()
            .filter(|sender| **sender != session.id)
            .and_then(|sender| self.loaded().get(sender).cloned());
        let address = session.address();
        let Some((loaded, inbox)) = loaded.as_ref().and_then(|loaded| {
            let inbox = loaded.peer_wake.inbox()?;
            inbox.registered(&address, key).then_some((loaded, inbox))
        }) else {
            return;
        };
        let peer_wake = &session.peer_wake;
        let reports = peer_wake.reports_to().is_some();
        let Some(owed_as) = self.jobs.owe_joined(&session.job, turn, sender, reports) else {
            return;
        };
        self.asked_more(session, sender);
        let mut owed = match owed_as {
            OwedAs::Starter => peer_wake.owed(),
            OwedAs::Prompter => peer_wake.prompter(),
        };
        // One it owes already stands: the claim's own is dropped.
        let claimed = inbox.claim(&address, key);
        if let (None, Some(notice)) = (owed.as_ref(), claimed) {
            *owed = Some(Owed {
                notice,
                starter: sender.clone(),
                session: Arc::downgrade(loaded),
            });
        }
    }

    /// Notes that `sender`, whose message joined `session`'s running turn,
    /// asked more of it when `session` reports to `sender`: it owes a report
    /// made from here on. Call under `session`'s turn lock.
    pub(super) fn asked_more(&self, session: &LoadedSession, sender: &Addressed) {
        let report = session.peer_wake.report.as_ref();
        if let Some(report) = report.filter(|report| report.starter() == sender) {
            report.asked_more();
            self.jobs.owe_word(&session.job, sender);
        }
    }

    /// Tells `starter`, a session just loaded, of each turn it started that
    /// ended and whose end it has yet to take: an earlier daemon's end
    /// interrupted it, which that daemon could not tell, as the notice
    /// lived in its memory; it continued that interrupted turn and ended
    /// while `starter` was not loaded; or its notice was never delivered
    /// before `starter` unloaded or the daemon ended. And of each report a
    /// session made to `starter` that it has yet to take, whatever that
    /// session did since. And of each session that reports to `starter` and
    /// stopped without the report it owes:
    /// one not loaded, which a daemon's end stopped, or that settled while
    /// `starter` was not loaded to hear. So a lead that loads after a
    /// restart hears once of each workstream the restart stopped. And of
    /// each session that reports to `starter`, reported, and waits on an
    /// unmerged pull request since the daemon started (see
    /// `restart_notice`).
    ///
    /// A turn that continues one, or runs, or a session that reports to
    /// `starter` and still works on what it owes, owes `starter` from here
    /// on, as if `starter` had been loaded as it started. Only a session
    /// whose client takes the daemon's turns hears, as of any started
    /// turn's end; one that loads otherwise is told when it next loads with
    /// such a client. Call holding no lock: it takes each loaded session's
    /// turn lock in turn, the lock a turn ends under, so each turn either
    /// ended before and is told here, or tells as it ends.
    pub(super) fn tell_untold_ends(&self, starter: &Arc<LoadedSession>) {
        let Some(inbox) = starter.peer_wake.inbox() else {
            return;
        };
        let starter_address = starter.address();
        let others: Vec<Arc<LoadedSession>> = self
            .loaded()
            .values()
            .filter(|loaded| loaded.id != starter.id)
            .cloned()
            .collect();
        let owe = |session: &LoadedSession, owed_as: OwedAs| {
            let mut owed = match owed_as {
                OwedAs::Starter => session.peer_wake.owed(),
                OwedAs::Prompter => session.peer_wake.prompter(),
            };
            if owed.is_none() {
                *owed = Some(Owed {
                    notice: inbox.expect(session.address()),
                    starter: starter_address.clone(),
                    session: Arc::downgrade(starter),
                });
            }
        };
        let (mut ends, mut stops) = (Vec::new(), Vec::new());
        for session in &others {
            let _turn = session.turn();
            // It tells of its own end once it continues.
            if self.restart_resumes.waits(&session.id) {
                continue;
            }
            let ended = match self.jobs.owing(&session.job, &starter_address) {
                Owing::Nothing => false,
                Owing::Running(owed_as) => {
                    owe(session, owed_as);
                    continue;
                }
                Owing::Ended(end) => {
                    ends.push(end);
                    true
                }
            };
            let owes = self
                .jobs
                .word_of(&session.job)
                .is_some_and(|owed| owed.starter == starter_address);
            if !owes {
                continue;
            }
            // Still at work on it, or news may wake it to, unless the end
            // told here, of a turn a daemon's end interrupted, is its word:
            // it tells as it reports or stops.
            if !ended && session.peer_wake.reports_to().is_some() && !session.nothing_may_wake() {
                owe(session, OwedAs::Starter);
            } else if let Some(stopped) = self.jobs.stop_word(&session.job, &starter_address) {
                stops.push(stopped);
            }
        }
        // The rest are not loaded, so none ends a turn meanwhile. A turn
        // that will continue tells of its own end instead, and a session
        // pull request news reopens may still report: one the idle unload
        // took, which had nothing else to wait for. One a daemon's end took
        // may have lost other work or an open question with it, so it
        // stopped though news may open it too.
        let skip = |session: &SessionId| {
            others.iter().any(|other| other.id == *session) || self.restart_resumes.waits(session)
        };
        let news_reopens = self.news_reopens();
        let wakes = |session: &SessionId| skip(session) || news_reopens(session);
        ends.extend(self.jobs.untold_ends(&starter_address, skip));
        stops.extend(self.jobs.stop_words(&starter_address, wakes));
        // Reports first: whatever else a session did came after its report.
        for untold in self.jobs.all_untold_reports(|to| *to == starter_address) {
            let delivered = Delivered::Report(untold.report.id.clone());
            let receipt = receipt_on(&self.jobs, untold.job, delivered);
            let session = Addressed::Here(untold.session);
            inbox.tell_report(session, untold.title, untold.report, receipt);
        }
        // Then stops: an end of the same session replaces its stop, as the
        // fuller word, and both receipts run once it is delivered.
        for stopped in stops {
            let receipt = receipt_on(
                &self.jobs,
                stopped.job,
                Delivered::Stopped {
                    starter: starter_address.clone(),
                },
            );
            inbox.tell_stopped(
                Addressed::Here(stopped.session),
                stopped.title,
                stopped.stop,
                receipt,
            );
        }
        for end in ends {
            self.tell_untold(inbox, &starter_address, end);
        }
        // Last: a session told anything else here is told that instead.
        let news_opens = self.opened_by_news();
        let wakes = |session: &SessionId| wakes(session) || news_opens.contains(session);
        self.tell_restarted(&starter_address, inbox, wakes);
        // And what other machines told it of theirs (see `remote_notices`).
        self.tell_kept_for(starter, inbox);
    }

    /// Tells `inbox`, `starter`'s, of `end`, a turn's end it has yet to
    /// take, which the turn's job keeps until the notice is delivered. A
    /// turn a daemon's end interrupted after its session asked a question
    /// it still waits on tells its starter that the session stopped waiting
    /// for the answer, naming the question, as a session whose turn ended
    /// before the daemon's end does (see `JobRegistry::stop_word`).
    pub(super) fn tell_untold(&self, inbox: &PeerInbox, starter: &Addressed, end: UntoldEnd) {
        let peer_end = end.peer_end();
        let delivered = Delivered::End {
            turn: end.turn,
            starter: starter.clone(),
        };
        let receipt = receipt_on(&self.jobs, end.job, delivered);
        let session = Addressed::Here(end.session);
        match (peer_end, end.asking) {
            (PeerTurnEnd::Interrupted, Some(ask)) => {
                inbox.tell_stopped(session, end.title, Stop::Asking { ask }, receipt);
            }
            (peer_end, _) => inbox.tell_ended(session, end.title, peer_end, receipt),
        }
    }

    /// Makes `session`'s turn `turn`, which continues one a restart
    /// interrupted, owe its end to `to`, a session the interrupted turn owed
    /// it as `owed_as` says: on the turn's job, and in memory when `to` is
    /// loaded and hears of its starts. One not loaded then hears of the end
    /// as it loads (see [`Self::tell_untold_ends`]). Call under `session`'s
    /// turn lock, right after the turn started.
    pub(super) fn carry_owed(
        &self,
        session: &LoadedSession,
        turn: &wire::TurnId,
        owed_as: OwedAs,
        to: Addressed,
    ) {
        let owed = self.loaded_at(&to).and_then(|loaded| {
            Some(Owed {
                notice: loaded.peer_wake.inbox()?.expect(session.address()),
                starter: to.clone(),
                session: Arc::downgrade(&loaded),
            })
        });
        let mut carried = match owed_as {
            OwedAs::Starter => {
                self.jobs.owe_starter(&session.job, turn, &to);
                session.peer_wake.owed()
            }
            OwedAs::Prompter => {
                self.jobs.owe_prompter(&session.job, turn, &to);
                session.peer_wake.prompter()
            }
        };
        if owed.is_some() {
            *carried = owed;
        }
    }
}

impl LoadedSession {
    /// Keeps `reports`, which the session's turn that is ending made, on its
    /// job, until its starter took each. Call before the job records the
    /// turn's end, so a daemon that ends in between loses none.
    pub(super) fn keep_reports(&self, reports: Vec<Report>) {
        if let Some(starter) = self.peer_wake.reports_to() {
            self.jobs.keep_reports(&self.job, starter, reports);
        }
    }

    /// Puts on disk all that the job records once the turn under way ends as
    /// `end` with `outcome` (see `Self::end_turn`), which is still to be
    /// called. Call under the turn lock, and await the write without it.
    pub(super) fn end_ahead(
        &self,
        end: &TurnEnd,
        outcome: Option<&wire::TurnOutcome>,
    ) -> impl Future<Output = ()> + Send + 'static {
        let word = self.jobs.word_of(&self.job);
        let told = self
            .peer_wake
            .ending(end, outcome, word.as_ref(), StarterReport::peek);
        let starter = told.notice();
        let reports = (self.peer_wake.reports_to())
            .map(|starter| KeptReport::to(starter, told.reports))
            .unwrap_or_default();
        let ending = TurnEnding {
            outcome: outcome.cloned(),
            reports,
            starter,
            word: told.word,
            left: self.background.left(),
        };
        self.jobs.end_ahead(&self.job, end, Some(ending))
    }

    /// Tells `owed`, the session that started turn `turn`, if it is loaded
    /// to hear, every report of the session it has yet to take, in order,
    /// then `end`, if the turn tells how it ended. Call once the job
    /// recorded the end, so a starter that looks once told finds the turn
    /// ended.
    pub(super) fn tell_ended(
        &self,
        turn: &wire::TurnId,
        owed: Option<Owed>,
        end: Option<PeerTurnEnd>,
    ) {
        let Some(owed) = owed else {
            return;
        };
        self.tell_reports(&owed);
        if let Some(end) = end {
            let receipt = self.receipt(Delivered::End {
                turn: turn.clone(),
                starter: owed.starter().clone(),
            });
            owed.tell_ended(self.feed.name(), end, receipt);
        }
    }

    /// Tells the starter, if it is loaded to hear, the reports of the turn
    /// that just ended though the session still owes it one, as when it asked
    /// for more after them: the notice stays owed for that one.
    pub(super) fn tell_earlier_reports(&self) {
        if let Some(owed) = &*self.peer_wake.owed() {
            self.tell_reports(owed);
        }
    }

    /// Tells `owed` every report of the session it has yet to take, in
    /// order.
    fn tell_reports(&self, owed: &Owed) {
        for untold in self.jobs.untold_reports(&self.job, owed.starter()) {
            let receipt = self.receipt(Delivered::Report(untold.report.id.clone()));
            owed.tell_report(untold, receipt);
        }
    }

    /// How the daemon names the session: as one of its own.
    pub(super) fn address(&self) -> Addressed {
        Addressed::Here(self.id.clone())
    }

    /// What runs once the notice `delivered` of the session's job reaches
    /// its starter: the job no longer keeps it to tell again (see
    /// `jobs::Delivered`).
    pub(super) fn receipt(&self, delivered: Delivered) -> Receipt {
        receipt_on(&self.jobs, self.job.clone(), delivered)
    }
}

/// What runs once the notice `delivered` of job `job` reaches its starter.
fn receipt_on(jobs: &Arc<JobRegistry>, job: JobId, delivered: Delivered) -> Receipt {
    let jobs = Arc::downgrade(jobs);
    Receipt::new(move || {
        if let Some(jobs) = jobs.upgrade() {
            jobs.delivered(&job, &delivered);
        }
    })
}

/// The questions `events`, those of one change of the session's input
/// requests, asked: each request and what it asks. Each request opens once.
/// The caller leaves out those for the user alone, which the wire does not
/// mark.
pub(super) fn asked_questions(
    events: &[wire::SessionEvent],
) -> Vec<(wire::InputRequestId, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            wire::SessionEvent::InputRequested { request } => match &request.ask {
                wire::Ask::Question(question) => Some((request.id, ask_of(question))),
                // Only a person answers these, and their client shows them.
                wire::Ask::Approval(_)
                | wire::Ask::PlanApproval(_)
                | wire::Ask::Secret(_)
                | wire::Ask::SessionSecret(_) => None,
                // `Unknown`, or an ask a newer protocol adds (`Ask` is
                // non-exhaustive).
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Marks each request of `events` that `told` names as held by `starter`,
/// which was told of it, one of this daemon's sessions: a request names its
/// holder by session id.
pub(super) fn mark_told(
    events: &mut [wire::SessionEvent],
    told: &[(wire::InputRequestId, String)],
    starter: &SessionId,
) {
    for event in events {
        if let wire::SessionEvent::InputRequested { request } = event {
            if told.iter().any(|(id, _)| *id == request.id) {
                request.set_held_by(Some(wire::SessionId::new(starter.as_str())));
            }
        }
    }
}

/// What `question` asks: its title, else its first question's prompt.
pub(super) fn ask_of(question: &wire::QuestionAsk) -> String {
    std::iter::once(&question.title)
        .chain(question.questions.iter().map(|asked| &asked.prompt))
        .find(|text| !text.trim().is_empty())
        .cloned()
        .unwrap_or_default()
}

impl UntoldEnd {
    /// How the turn's end reads to its starter, with the report a rho
    /// before 3.32 kept on it, if any. A turn of a session that reports to
    /// its starter that answered goes untold only if a content filter stopped
    /// it (see [`Ended::end`]).
    pub(super) fn peer_end(&self) -> PeerTurnEnd {
        turn_end(&self.end, self.outcome.as_ref(), self.report)
    }
}

/// How a turn that ended as `end` with `outcome`, its answer being
/// `report` if it is one, reads to its starter.
pub(super) fn turn_end(
    end: &TurnEnd,
    outcome: Option<&wire::TurnOutcome>,
    report: Option<ReportKind>,
) -> PeerTurnEnd {
    match end {
        TurnEnd::Completed => match outcome {
            Some(wire::TurnOutcome::Answered { text, stop }) => PeerTurnEnd::Answered {
                answer: text.clone(),
                stop: *stop,
                report,
            },
            Some(wire::TurnOutcome::MaxSteps { text }) => PeerTurnEnd::StepLimit {
                reply: text.clone(),
            },
            // A completed turn records one of those two, unless the daemon
            // stops, when it records none (see `DaemonView::end`).
            Some(_) | None => PeerTurnEnd::Interrupted,
        },
        TurnEnd::Failed(error) => PeerTurnEnd::Failed {
            error: error.clone(),
        },
        TurnEnd::Cancelled => PeerTurnEnd::Cancelled,
        TurnEnd::TimedOut { timeout_ms } => PeerTurnEnd::TimedOut {
            timeout_ms: *timeout_ms,
        },
        TurnEnd::Interrupted => PeerTurnEnd::Interrupted,
    }
}

#[cfg(test)]
#[path = "peer_wake_tests.rs"]
mod tests;
