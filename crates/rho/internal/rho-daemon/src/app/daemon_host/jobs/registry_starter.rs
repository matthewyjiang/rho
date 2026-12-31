//! What a session job's turns owe the session that started them: whether
//! a turn owes its starter the notice of its end, what a session that
//! reports to its starter owes it between turns, and the ends and stops no
//! starter took yet (see `sessions/peer_wake.rs`). The reports it made are
//! kept beside them (see `registry_reports.rs`).
//!
//! Notices live in the starter's memory until its turn takes them, so the
//! record keeps what was told until the notice is delivered
//! ([`JobRegistry::delivered`]): a daemon restart before then tells it
//! again as the starter loads.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use rho_sessions::app::{
    peer_sessions::Stop, session_address::Addressed, starter_report::ReportId,
};

use super::{persist, reports, starter_job, JobRegistry};
use crate::app::daemon_host::jobs::{
    JobId, JobRecord, JobState, JobStore, JobSubject, TurnEnd, TurnRecord,
};

/// What a session that reports to its starter owes it between turns, as
/// its job keeps it ([`JobRecord::word`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app::daemon_host) struct OwedWord {
    /// The session it reports to.
    pub(in crate::app::daemon_host) starter: Addressed,
    #[serde(flatten)]
    pub(in crate::app::daemon_host) word: Word,
}

/// Where a session that reports to its starter stands with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "word", rename_all = "snake_case")]
pub(in crate::app::daemon_host) enum Word {
    /// It owes a report: its starter asked for work it has not reported
    /// on.
    Working,
    /// Its last turn answered with `answer` and no report; something may
    /// still wake it to report.
    Unreported { answer: String },
    /// It stopped without a report: it settled with nothing left to wake
    /// it, its last turn having answered with `answer`, or a daemon's end
    /// stopped it, with `answer` absent. Its starter was told, or is told
    /// as it loads, and hears no more of it once that notice is delivered.
    Stopped { answer: Option<String> },
}

/// What a turn's end does to the word its session owes its starter (see
/// [`JobRegistry::end_turn`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum WordChange {
    /// Nothing: the session does not report to its starter, or the turn
    /// did not answer.
    Keep,
    /// The turn made a report, however it ended: the session owes nothing
    /// more.
    Reported,
    /// The turn answered with `answer` and no report: a session that owes
    /// a report now owes it with that answer.
    Answered { answer: String },
    /// The turn ended without answering, as one that failed, and its end is
    /// told: that notice, which the turn's record keeps until it is
    /// delivered, is the word the session owed, so it owes nothing more
    /// until its starter prompts it again.
    Told,
}

impl WordChange {
    /// Applies the change to `record`'s word.
    pub(super) fn apply(self, record: &mut JobRecord) {
        match self {
            Self::Keep => {}
            Self::Reported => record.word = None,
            Self::Answered { answer } => {
                if let Some(owed) = &mut record.word {
                    owed.word = Word::Unreported { answer };
                }
            }
            Self::Told => record.word = None,
        }
    }
}

/// A notice that was delivered: its starter's turn took it (see
/// [`JobRegistry::delivered`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum Delivered {
    /// The notice of turn `turn`'s end.
    End {
        turn: rho_protocol::TurnId,
        starter: Addressed,
    },
    /// The notice that the session stopped without a report.
    Stopped { starter: Addressed },
    /// The notice of the report it names.
    Report(ReportId),
}

/// A session that stopped without a report, its starter to be told (see
/// [`JobRegistry::stop_words`]).
pub(in crate::app::daemon_host) struct StoppedWord {
    pub(in crate::app::daemon_host) job: JobId,
    pub(in crate::app::daemon_host) session: rho_sdk::SessionId,
    pub(in crate::app::daemon_host) title: Option<String>,
    /// How it stopped: while waiting on the answer to a question it asked
    /// without waiting (see `sessions/self_questions.rs`), or else after
    /// its last turn's answer, or before any.
    pub(in crate::app::daemon_host) stop: Stop,
}

/// A session that reports to its starter, as its job last recorded (see
/// [`JobRegistry::reporters`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct Reporter {
    pub(in crate::app::daemon_host) starter: Addressed,
    pub(in crate::app::daemon_host) session: rho_sdk::SessionId,
    pub(in crate::app::daemon_host) title: Option<String>,
}

impl JobRegistry {
    /// Records that job `id`'s session, as it just opened, reports to
    /// `starter`, or to nobody.
    pub(in crate::app::daemon_host) fn set_reports_to(
        &self,
        id: &JobId,
        starter: Option<&Addressed>,
    ) {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return;
        };
        if record.reports_to.as_ref() != starter {
            record.reports_to = starter.cloned();
            persist(&self.store, record);
        }
    }

    /// Every session that reports to its starter and whose last turn
    /// completed, as the latest job of its turns recorded them. One whose
    /// last turn ended otherwise was told so.
    pub(in crate::app::daemon_host) fn reporters(&self) -> Vec<Reporter> {
        latest_session_jobs(self.lock().values())
            .into_iter()
            .filter(|(_, record)| matches!(record.state, JobState::Ended(TurnEnd::Completed)))
            .filter_map(|(session, record)| {
                Some(Reporter {
                    starter: record.reports_to.clone()?,
                    session: session.clone(),
                    title: record.title.clone(),
                })
            })
            .collect()
    }

    /// Records that job `id`'s turn `turn` owes session `starter` the notice
    /// of its end, as the `sessions` call that started it asked (see
    /// `sessions/peer_wake.rs`). Does nothing once another turn started.
    pub(in crate::app::daemon_host) fn owe_starter(
        &self,
        id: &JobId,
        turn: &rho_protocol::TurnId,
        starter: &Addressed,
    ) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            let current = record.turn.as_mut();
            if let Some(turn) = current.filter(|current| current.id == *turn) {
                turn.starter = Some(starter.clone());
                persist(&self.store, record);
            }
        }
    }

    /// Records that job `id`'s turn `turn`, of a session that reports to
    /// another, owes session `prompter`, whose call started it, the notice
    /// of its end too (see `sessions/peer_wake.rs`). Does nothing once
    /// another turn started.
    pub(in crate::app::daemon_host) fn owe_prompter(
        &self,
        id: &JobId,
        turn: &rho_protocol::TurnId,
        prompter: &Addressed,
    ) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            let current = record.turn.as_mut();
            if let Some(turn) = current.filter(|current| current.id == *turn) {
                turn.prompter = Some(prompter.clone());
                persist(&self.store, record);
            }
        }
    }

    /// Records that job `id`'s turn `turn`, which a message of `sender`
    /// joined, owes `sender` the notice of its end, and says as what: as its
    /// starter when it owes none yet and its session does not `report` to
    /// one, else as its prompter. The session that started this one joins as
    /// prompter only: as the turn's starter it would hold the questions of a
    /// turn it did not start (see [`Self::may_answer`]). `None` when it owes
    /// two other sessions already, or another turn started.
    pub(in crate::app::daemon_host) fn owe_joined(
        &self,
        id: &JobId,
        turn: &rho_protocol::TurnId,
        sender: &Addressed,
        reports: bool,
    ) -> Option<OwedAs> {
        let mut jobs = self.lock();
        let started_session = starter_job(&jobs, id)
            .and_then(|starter| starter.subject.session())
            .is_some_and(|starter| sender.local() == Some(starter));
        let record = jobs.get_mut(id)?;
        let current = record.turn.as_mut().filter(|now| now.id == *turn)?;
        if let Some(owed_as) = owed_as(current, sender) {
            return Some(owed_as);
        }
        let (owed, owed_as) = if current.starter.is_none() && !reports && !started_session {
            (&mut current.starter, OwedAs::Starter)
        } else if current.prompter.is_none() {
            (&mut current.prompter, OwedAs::Prompter)
        } else {
            return None;
        };
        *owed = Some(sender.clone());
        persist(&self.store, record);
        Some(owed_as)
    }

    /// Job `id`'s turn `turn` ended before it began, and its prompt's
    /// answer told the session that prompted it so: the turn owes that
    /// session no notice.
    pub(in crate::app::daemon_host) fn forget_prompter(
        &self,
        id: &JobId,
        turn: &rho_protocol::TurnId,
    ) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            let reports = record.reports_to.is_some();
            let current = record.turn.as_mut();
            if let Some(turn) = current.filter(|current| current.id == *turn) {
                let prompter = turn.prompter.take();
                // The prompt's sender too, unless its session reports to it.
                // A turn that continues an interrupted one is recorded begun
                // from the start: its starter sent no prompt that was answered.
                let sender = (!reports && !turn.began)
                    .then(|| turn.starter.take())
                    .flatten();
                if prompter.or(sender).is_some() {
                    persist(&self.store, record);
                }
            }
        }
    }

    /// Records that job `id`'s session, which reports to `starter`, owes it
    /// a report: `starter` just asked it for work.
    pub(in crate::app::daemon_host) fn owe_word(&self, id: &JobId, starter: &Addressed) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            record.word = Some(OwedWord {
                starter: starter.clone(),
                word: Word::Working,
            });
            persist(&self.store, record);
        }
    }

    /// What job `id`'s session owes the session it reports to, if anything.
    pub(in crate::app::daemon_host) fn word_of(&self, id: &JobId) -> Option<OwedWord> {
        self.lock().get(id)?.word.clone()
    }

    /// Job `id`'s session, which reports to its starter, settled with
    /// nothing left to wake it: should its last turn have answered without
    /// a report, it stopped without one. Returns the starter and that
    /// answer, the stop recorded. Never once a turn started: a turn's start
    /// puts the word back to working under this lock (see
    /// [`JobRegistry::start_turn`]), so a stop is never told after it.
    pub(in crate::app::daemon_host) fn stop_unreported(
        &self,
        id: &JobId,
    ) -> Option<(Addressed, String)> {
        let mut jobs = self.lock();
        let record = jobs.get_mut(id)?;
        let owed = record.word.as_mut()?;
        let Word::Unreported { answer } = &owed.word else {
            return None;
        };
        let answer = answer.clone();
        owed.word = Word::Stopped {
            answer: Some(answer.clone()),
        };
        let starter = owed.starter.clone();
        persist(&self.store, record);
        Some((starter, answer))
    }

    /// Job `id`'s session, which reports to `starter`, is not working on
    /// what it owes `starter`, as a starter that just loaded finds it: it
    /// is not loaded, as after a daemon's end, or settled. Records the
    /// stop and returns it, unless the session owes `starter` nothing or a
    /// turn of it is under way.
    pub(in crate::app::daemon_host) fn stop_word(
        &self,
        id: &JobId,
        starter: &Addressed,
    ) -> Option<StoppedWord> {
        stop(&self.store, self.lock().get_mut(id)?, starter)
    }

    /// [`Self::stop_word`] for every session that owes `starter` word,
    /// but those `skip` names, as one this daemon has loaded.
    pub(in crate::app::daemon_host) fn stop_words(
        &self,
        starter: &Addressed,
        skip: impl Fn(&rho_sdk::SessionId) -> bool,
    ) -> Vec<StoppedWord> {
        let mut jobs = self.lock();
        jobs.values_mut()
            .filter(|record| {
                record
                    .subject
                    .session()
                    .is_none_or(|session| !skip(session))
            })
            .filter_map(|record| stop(&self.store, record, starter))
            .collect()
    }

    /// Job `id`'s notice `delivered` reached its starter: the record no
    /// longer keeps it to tell again. Does nothing once a later turn or
    /// word replaced what the notice told.
    pub(in crate::app::daemon_host) fn delivered(&self, id: &JobId, delivered: &Delivered) {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return;
        };
        let changed = match delivered {
            Delivered::End { turn, starter } => {
                let ended = record.turn.as_mut().filter(|ended| ended.id == *turn);
                ended.is_some_and(|ended| match owed_as(ended, starter) {
                    Some(OwedAs::Starter) => {
                        ended.starter = None;
                        true
                    }
                    Some(OwedAs::Prompter) => {
                        ended.prompter = None;
                        true
                    }
                    None => false,
                })
            }
            Delivered::Stopped { starter } => {
                let stopped = record.word.as_ref().is_some_and(|owed| {
                    owed.starter == *starter && matches!(owed.word, Word::Stopped { .. })
                });
                if stopped {
                    record.word = None;
                }
                stopped
            }
            Delivered::Report(id) => reports::delivered(record, id),
        };
        if changed {
            persist(&self.store, record);
        }
        drop(jobs);
        // A linked machine is sent the notice right after.
        self.wait_saved(id);
    }

    /// The session job `id`'s last turn tells of its end, if one does.
    pub(in crate::app::daemon_host) fn starter_of(&self, id: &JobId) -> Option<Addressed> {
        self.lock().get(id)?.turn.as_ref()?.starter.clone()
    }

    /// The sessions job `id`'s last turn tells of its end, and as what.
    pub(in crate::app::daemon_host) fn owed_of(&self, id: &JobId) -> Vec<(OwedAs, Addressed)> {
        let jobs = self.lock();
        let Some(turn) = jobs.get(id).and_then(|record| record.turn.as_ref()) else {
            return Vec::new();
        };
        [
            (OwedAs::Starter, &turn.starter),
            (OwedAs::Prompter, &turn.prompter),
        ]
        .into_iter()
        .filter_map(|(owed_as, to)| Some((owed_as, to.clone()?)))
        .collect()
    }

    /// What job `id`'s last turn owes `starter`, whose call started it or
    /// the interrupted turn it continues. Call under the job's session's
    /// turn lock, which the turn ends under.
    pub(in crate::app::daemon_host) fn owing(&self, id: &JobId, starter: &Addressed) -> Owing {
        let jobs = self.lock();
        let Some(record) = jobs.get(id) else {
            return Owing::Nothing;
        };
        let Some(owed) = record.turn.as_ref().and_then(|turn| owed_as(turn, starter)) else {
            return Owing::Nothing;
        };
        if record.state.in_progress() {
            return Owing::Running(owed);
        }
        match untold(id, record, starter) {
            Some(untold) => Owing::Ended(untold),
            None => Owing::Nothing,
        }
    }

    /// Job `id`'s last turn's end, which `starter` has yet to take, if it
    /// ended so: see [`Self::untold_ends`].
    pub(in crate::app::daemon_host) fn untold_end(
        &self,
        id: &JobId,
        starter: &Addressed,
    ) -> Option<UntoldEnd> {
        untold(id, self.lock().get(id)?, starter)
    }

    /// The ended last turns that `starter` started, or that continue one it
    /// started, which `starter` has yet to take: a daemon's end interrupted
    /// them, they ended while `starter` was not loaded to hear, or their
    /// notice was not delivered before `starter` unloaded or the daemon
    /// ended. Leaves out the sessions `skip` names, as one whose turn will
    /// continue and tell of its own end. Each stays recorded until its
    /// notice is [`Self::delivered`].
    pub(in crate::app::daemon_host) fn untold_ends(
        &self,
        starter: &Addressed,
        skip: impl Fn(&rho_sdk::SessionId) -> bool,
    ) -> Vec<UntoldEnd> {
        let jobs = self.lock();
        jobs.iter()
            .filter(|(_, record)| {
                record
                    .subject
                    .session()
                    .is_none_or(|session| !skip(session))
            })
            .filter_map(|(id, record)| untold(id, record, starter))
            .collect()
    }

    /// Job `id`'s last turn's end, for each session of another machine's
    /// that has yet to take it: the session whose call started it, and the
    /// one whose call prompted it, should each be another machine's. The
    /// daemon hands each to that machine's outbox (`mesh::outbox`), then
    /// records it [`Self::delivered`].
    pub(in crate::app::daemon_host) fn remote_ends(
        &self,
        id: &JobId,
    ) -> Vec<(rho_protocol::SessionAddress, UntoldEnd)> {
        let jobs = self.lock();
        jobs.get(id)
            .map(|record| remote_ends(id, record))
            .unwrap_or_default()
    }

    /// [`Self::remote_ends`] of every job, but those of the sessions `skip`
    /// names, as one whose turn will continue and tell of its own end.
    pub(in crate::app::daemon_host) fn all_remote_ends(
        &self,
        skip: impl Fn(&rho_sdk::SessionId) -> bool,
    ) -> Vec<(rho_protocol::SessionAddress, UntoldEnd)> {
        let jobs = self.lock();
        jobs.iter()
            .filter(|(_, record)| {
                record
                    .subject
                    .session()
                    .is_none_or(|session| !skip(session))
            })
            .flat_map(|(id, record)| remote_ends(id, record))
            .collect()
    }

    /// The sessions of other machines that sessions here report to and owe
    /// word, each once.
    pub(in crate::app::daemon_host) fn remote_reported_to(
        &self,
    ) -> Vec<rho_protocol::SessionAddress> {
        let jobs = self.lock();
        let mut starters: Vec<rho_protocol::SessionAddress> = jobs
            .values()
            .filter_map(|record| record.word.as_ref()?.starter.clone().into_remote())
            .collect();
        starters.sort_by(|left, right| {
            (&left.machine, &left.session).cmp(&(&right.machine, &right.session))
        });
        starters.dedup();
        starters
    }
}

/// `record`'s, job `id`'s, last turn's end, for each session of another
/// machine's it owes and that has yet to take it.
/// None while a restart in place marked the turn to continue: the turn that
/// continues it tells of its own end, or the end is handed over once it
/// stays interrupted (see `sessions::restart_resume`).
fn remote_ends(id: &JobId, record: &JobRecord) -> Vec<(rho_protocol::SessionAddress, UntoldEnd)> {
    if record.resume_after_restart {
        return Vec::new();
    }
    let Some(turn) = record.turn.as_ref() else {
        return Vec::new();
    };
    [turn.starter.as_ref(), turn.prompter.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|owed| {
            let Addressed::There(address) = owed else {
                return None;
            };
            Some((address.clone(), untold(id, record, owed)?))
        })
        .collect()
}

/// What a session job's turn that ended still owes the session that
/// started it, as [`JobRegistry::end_turn`] records with the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum StarterNotice {
    /// Nothing: the turn tells nothing of itself but the reports it made,
    /// which are kept apart (see `registry_reports.rs`).
    Nothing,
    /// The notice of its end, if the turn owes one, kept until the notice
    /// is delivered.
    Owed,
    /// The same, but the turn goes on in one the daemon starts, the next
    /// daemon if this one ends first, which tells its own end instead.
    GoesOn,
}

impl StarterNotice {
    /// Records what `turn`, which just ended, still owes its starter.
    pub(super) fn record(self, turn: &mut TurnRecord) {
        match self {
            Self::Nothing => turn.starter = None,
            Self::Owed | Self::GoesOn => {}
        }
    }
}

/// What a session job's last turn owes the session that started it (see
/// [`JobRegistry::owing`]).
pub(in crate::app::daemon_host) enum Owing {
    Nothing,
    /// The turn runs, and tells of its end as it ends, to the session owed
    /// as this says.
    Running(OwedAs),
    /// The turn ended, and `starter` has yet to take its end.
    Ended(UntoldEnd),
}

/// How a turn owes a session the notice of its end (see [`Owing`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum OwedAs {
    /// As the session whose call started it, or the first whose message
    /// joined it when no session's call did; or, for a session that reports
    /// to its starter, as that starter, who reads what it reported.
    Starter,
    /// As another session, whose message started or joined it, the only one
    /// owed when the session that started this one joined a turn no
    /// session's call started: it hears how the turn ended, never a report.
    Prompter,
}

/// How `turn` owes `session` the notice of its end, if it owes it one.
fn owed_as(turn: &TurnRecord, session: &Addressed) -> Option<OwedAs> {
    if turn.starter.as_ref() == Some(session) {
        Some(OwedAs::Starter)
    } else if turn.prompter.as_ref() == Some(session) {
        Some(OwedAs::Prompter)
    } else {
        None
    }
}

/// The job of each session's turns in `jobs`, the last one of a session
/// that has several.
pub(super) fn latest_session_jobs<'a>(
    jobs: impl IntoIterator<Item = &'a JobRecord>,
) -> HashMap<&'a rho_sdk::SessionId, &'a JobRecord> {
    let mut latest: HashMap<&rho_sdk::SessionId, &JobRecord> = HashMap::new();
    for record in jobs {
        let JobSubject::Session { session } = &record.subject else {
            continue;
        };
        let last = latest.entry(session).or_insert(record);
        if last.order() < record.order() {
            *last = record;
        }
    }
    latest
}

/// Job `id`'s last turn's end, `record`'s, if `starter` has yet to take
/// it.
fn untold(id: &JobId, record: &JobRecord, starter: &Addressed) -> Option<UntoldEnd> {
    let JobSubject::Session { session } = &record.subject else {
        return None;
    };
    let (JobState::Ended(end), Some(turn)) = (&record.state, record.turn.as_ref()) else {
        return None;
    };
    // Only the starter holds the questions its session asks, and hears of
    // them.
    let (report, asking) = match owed_as(turn, starter)? {
        OwedAs::Starter => (turn.report, super::questions::waits_on(record)),
        OwedAs::Prompter => (None, None),
    };
    Some(UntoldEnd {
        job: id.clone(),
        turn: turn.id.clone(),
        session: session.clone(),
        title: record.title.clone(),
        end: end.clone(),
        outcome: record.outcome.clone(),
        report,
        asking,
    })
}

/// Records that `record`'s session, which reports to `starter`, stopped
/// without a report (see [`JobRegistry::stop_word`]).
fn stop(store: &JobStore, record: &mut JobRecord, starter: &Addressed) -> Option<StoppedWord> {
    let JobSubject::Session { session } = &record.subject else {
        return None;
    };
    // A turn under way, as one a reopen just started, works on it.
    if record.state.in_progress() {
        return None;
    }
    let owed = record
        .word
        .as_mut()
        .filter(|owed| owed.starter == *starter)?;
    let answer = match &owed.word {
        Word::Working => None,
        Word::Unreported { answer } => Some(answer.clone()),
        Word::Stopped { answer } => answer.clone(),
    };
    // Each load of the starter tells a stop again until it is delivered,
    // which writes it once.
    let first = !matches!(owed.word, Word::Stopped { .. });
    owed.word = Word::Stopped {
        answer: answer.clone(),
    };
    let stop = match (super::questions::waits_on(record), answer) {
        (Some(ask), _) => Stop::Asking { ask },
        (None, Some(answer)) => Stop::Unreported { answer },
        (None, None) => Stop::Interrupted,
    };
    let stopped = StoppedWord {
        job: record.id.clone(),
        session: session.clone(),
        title: record.title.clone(),
        stop,
    };
    if first {
        persist(store, record);
    }
    Some(stopped)
}

/// A session's ended turn whose starter has yet to take its end (see
/// [`JobRegistry::untold_ends`]).
pub(in crate::app::daemon_host) struct UntoldEnd {
    pub(in crate::app::daemon_host) job: JobId,
    pub(in crate::app::daemon_host) turn: rho_protocol::TurnId,
    pub(in crate::app::daemon_host) session: rho_sdk::SessionId,
    pub(in crate::app::daemon_host) title: Option<String>,
    pub(in crate::app::daemon_host) end: TurnEnd,
    pub(in crate::app::daemon_host) outcome: Option<rho_protocol::TurnOutcome>,
    /// What the turn's answer reported, in a record a rho before 3.32 wrote
    /// (see [`TurnRecord::report`]).
    pub(in crate::app::daemon_host) report: Option<rho_sessions::app::starter_report::ReportKind>,
    /// What the open question its session asked without waiting asks, if
    /// one still waits, for a starter, which holds it. A turn a daemon's end
    /// interrupted tells this question's stop rather than its end (see
    /// `Sessions::tell_untold`).
    pub(in crate::app::daemon_host) asking: Option<String>,
}

#[cfg(test)]
#[path = "registry_starter_tests.rs"]
mod tests;
