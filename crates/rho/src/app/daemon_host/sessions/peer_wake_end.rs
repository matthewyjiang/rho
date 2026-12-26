//! What a turn's end tells the sessions it owes a notice, and does to what
//! the session owes its starter (see the parent module).

use std::future::Future;

use rho_protocol as wire;

use super::{
    super::{
        super::jobs::{
            KeptReport, OwedWord, StarterNotice, TurnEnd, TurnEnding, UntoldEnd, WordChange,
        },
        LoadedSession,
    },
    Owed, PeerWake,
};
use crate::app::{
    peer_sessions::PeerTurnEnd,
    starter_report::{Report, ReportKind, StarterReport},
};

/// What a turn that ended tells the session that started it, and does to
/// what the session owes it (see [`PeerWake::ended`]).
pub(in crate::app::daemon_host::sessions) struct Ended {
    /// The reports the turn made, oldest first.
    pub(in crate::app::daemon_host::sessions) reports: Vec<Report>,
    /// How the turn ended, if it tells that: a turn of a session that
    /// reports to its starter that answered tells its reports alone, unless
    /// a content filter stopped it before it reported.
    pub(in crate::app::daemon_host::sessions) end: Option<PeerTurnEnd>,
    /// Where to tell them, when the session that started the turn is loaded
    /// to hear; else the turn's job keeps them for its next load. Also
    /// `None` should the session still owe its starter a report: it owes it
    /// between turns now, which keeps the starter's notice owed (see
    /// `Word::Unreported`).
    pub(in crate::app::daemon_host::sessions) owed: Option<Owed>,
    /// What the end does to the word the session owes its starter.
    pub(in crate::app::daemon_host::sessions) word: WordChange,
}

impl Ended {
    /// What the turn's job keeps of its end for the session that started it.
    pub(in crate::app::daemon_host::sessions) fn notice(&self) -> StarterNotice {
        match self.end {
            Some(_) => StarterNotice::Owed,
            None => StarterNotice::Nothing,
        }
    }
}

impl PeerWake {
    /// What the turn that just ended as `end` with `outcome` tells the
    /// session that prompted it, when the session reports to another: the
    /// notice of its end, as it ended, with no report, which only the
    /// starter reads as one. Call under the turn lock.
    pub(in crate::app::daemon_host::sessions) fn prompted(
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
    pub(in crate::app::daemon_host::sessions) fn ended(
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
}

impl LoadedSession {
    /// Keeps `reports`, which the session's turn that is ending made, on its
    /// job, until its starter took each. Call before the job records the
    /// turn's end, so a daemon that ends in between loses none.
    pub(in crate::app::daemon_host::sessions) fn keep_reports(&self, reports: Vec<Report>) {
        if let Some(starter) = self.peer_wake.reports_to() {
            self.jobs.keep_reports(&self.job, starter, reports);
        }
    }

    /// Puts on disk all that the job records once the turn under way ends as
    /// `end` with `outcome` (see `Self::end_turn`), which is still to be
    /// called. Call under the turn lock, and await the write without it.
    pub(in crate::app::daemon_host::sessions) fn end_ahead(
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
}

impl UntoldEnd {
    /// How the turn's end reads to its starter, with the report a rho
    /// before 3.32 kept on it, if any. A turn of a session that reports to
    /// its starter that answered goes untold only if a content filter stopped
    /// it (see [`Ended::end`]).
    pub(in crate::app::daemon_host::sessions) fn peer_end(&self) -> PeerTurnEnd {
        turn_end(&self.end, self.outcome.as_ref(), self.report)
    }
}

/// How a turn that ended as `end` with `outcome`, its answer being
/// `report` if it is one, reads to its starter.
pub(in crate::app::daemon_host::sessions) fn turn_end(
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
