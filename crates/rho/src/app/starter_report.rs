//! A session's reports to the session that started it, for a session
//! another session started as an agent that reports to its starter
//! (`starter_hears: reports`; see `agent::StarterHears`).
//!
//! Such a session works on its own between reports, so most of its turns
//! end telling its starter nothing. Its `report_to_starter` tool marks the
//! turn under way with a [`ReportKind`] in the session's [`StarterReport`],
//! and the next message the model ends on is the report's text. As the turn
//! ends the daemon tells the starter each report it made (see
//! `daemon_host::sessions::peer_wake`).
//!
//! That message need not be the turn's last: a steer that arrives while the
//! model writes it makes the same turn go on, and end with another. So the
//! text is taken as the message is complete ([`StarterReport::replied`]),
//! by what runs the turn: for Rho's loop as it saves the message (see
//! `session_runtime::persist`), for another runtime's agent as its run goes
//! on with a turn of the agent's after the one that message ended (see
//! `daemon_host::sessions::acp_turns`). News of background work never makes
//! a turn go on past its report: it waits for the session's next turn, so
//! the starter hears the report now.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rho_protocol::AnswerStop;
use rho_sdk::model::{ContentBlock, Message};
use serde::{Deserialize, Serialize};

use super::{mesh::addressed::Addressed, self_questions::SelfQuestions};

/// What a report says of the reporting session's work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReportKind {
    /// Its whole task is finished.
    Done,
    /// It can't go on without a decision its starter or a person makes.
    NeedsDecision,
    /// Something it can't fix stops it.
    Blocked,
}

impl ReportKind {
    /// Every kind, as the tool offers them.
    pub(crate) const ALL: [Self; 3] = [Self::Done, Self::NeedsDecision, Self::Blocked];

    /// The kind's name, as serde writes it.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::NeedsDecision => "needs_decision",
            Self::Blocked => "blocked",
        }
    }
}

/// Which report one is, from when it is written until its starter took it,
/// so nothing that keeps it tells it twice.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct ReportId(String);

impl ReportId {
    fn new() -> Self {
        Self(uuid::Uuid::new_v4().simple().to_string())
    }
}

impl std::fmt::Display for ReportId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A report as its starter reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Report {
    pub(crate) id: ReportId,
    pub(crate) kind: ReportKind,
    /// The message the model wrote as the report.
    pub(crate) text: String,
    /// Why the model stopped there, as a report it was cut off in reads so.
    pub(crate) stop: AnswerStop,
}

impl Report {
    /// A new report of `kind` that says `text`, the model having stopped
    /// there as `stop` says.
    pub(crate) fn new(kind: ReportKind, text: String, stop: AnswerStop) -> Self {
        Self {
            id: ReportId::new(),
            kind,
            text,
            stop,
        }
    }
}

/// Where a reporting session's turn makes its reports, whom it reports to,
/// and where it asks its own questions, which it does without waiting (see
/// `app::self_questions`). Cheap to clone; clones share the reports and the
/// questions.
#[derive(Clone, Debug)]
pub(crate) struct StarterReport {
    starter: Addressed,
    turn: Arc<Mutex<TurnReports>>,
    questions: SelfQuestions,
}

/// The reports of the turn under way, or of the one that just ended.
#[derive(Clone, Debug, Default)]
struct TurnReports {
    /// The report marked whose text the model has yet to write.
    marked: Option<(ReportId, ReportKind)>,
    /// Those written, oldest first.
    written: Vec<Report>,
    /// How many of them, the one marked included, came before the starter
    /// last asked for more in the turn, so none of those answers it.
    before_ask: usize,
}

impl StarterReport {
    /// The reports of a session that session `starter` started.
    pub(crate) fn to(starter: Addressed) -> Self {
        Self {
            starter,
            turn: Arc::default(),
            questions: SelfQuestions::new(),
        }
    }

    /// The session the reports go to.
    pub(crate) fn starter(&self) -> &Addressed {
        &self.starter
    }

    /// Where the session asks its own questions, and their answers arrive.
    pub(crate) fn questions(&self) -> &SelfQuestions {
        &self.questions
    }

    /// Marks the turn under way as reporting `kind`, in the next message the
    /// model ends on; a later mark ahead of that message replaces it.
    pub(crate) fn mark(&self, kind: ReportKind) {
        let mut turn = self.turn();
        // A mark it replaces makes no report, so the starter's message came
        // before this one (see `asked_more`).
        turn.before_ask = turn.before_ask.min(turn.written.len());
        turn.marked = Some((ReportId::new(), kind));
    }

    /// The model ended on the message `text`, with no tool call, though its
    /// turn may go on: the text of the report marked, if one is. A message
    /// that says nothing is not: the report may still be written.
    pub(crate) fn replied(&self, text: &str) {
        let mut turn = self.turn();
        if text.trim().is_empty() {
            return;
        }
        if let Some((id, kind)) = turn.marked.take() {
            turn.written.push(Report {
                id,
                ..Report::new(kind, text.to_owned(), AnswerStop::EndTurn)
            });
        }
    }

    /// Rho's loop saved its last message, `message`: as [`Self::replied`],
    /// if the model ended on it.
    pub(crate) fn saved(&self, message: &Message) {
        if let Some(reply) = ending_reply(message) {
            self.replied(&reply);
        }
    }

    /// The starter's message joined the turn under way: only a report the
    /// turn makes from here on answers it.
    pub(crate) fn asked_more(&self) {
        let mut turn = self.turn();
        turn.before_ask = turn.written.len() + usize::from(turn.marked.is_some());
    }

    /// How many of the turn's reports came before the starter last asked for
    /// more in it (see [`Self::asked_more`]); it stays until [`Self::take`].
    pub(crate) fn before_ask(&self) -> usize {
        self.turn().before_ask
    }

    /// Whether a report is marked whose text the model has yet to write.
    pub(crate) fn is_writing(&self) -> bool {
        self.turn().marked.is_some()
    }

    /// Whether the turn under way wrote a report.
    pub(crate) fn has_written(&self) -> bool {
        !self.turn().written.is_empty()
    }

    /// What the last report of the turn under way, or of the one that just
    /// ended, says, written or not; it stays until [`Self::take`].
    pub(crate) fn last(&self) -> Option<ReportKind> {
        let turn = self.turn();
        (turn.marked.as_ref().map(|(_, kind)| *kind))
            .or_else(|| turn.written.last().map(|report| report.kind))
    }

    /// The reports of the turn that just ended, oldest first, given its
    /// final `answer` and why the model stopped there, if it answered: the
    /// text of a report still marked, though it says nothing: its notice then
    /// says that the report is missing. One marked by a turn that did not
    /// answer was never written. The next turn starts with none.
    pub(crate) fn take(&self, answer: Option<(&str, AnswerStop)>) -> Vec<Report> {
        std::mem::take(&mut *self.turn()).ended(answer)
    }

    /// What [`Self::take`] would return, leaving it to take.
    pub(crate) fn peek(&self, answer: Option<(&str, AnswerStop)>) -> Vec<Report> {
        self.turn().clone().ended(answer)
    }

    fn turn(&self) -> MutexGuard<'_, TurnReports> {
        // Each change is whole once its line runs.
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl TurnReports {
    /// The turn's reports, as [`StarterReport::take`] says.
    fn ended(self, answer: Option<(&str, AnswerStop)>) -> Vec<Report> {
        let Self {
            marked,
            mut written,
            before_ask: _,
        } = self;
        let Some((text, stop)) = answer else {
            return written;
        };
        if let Some((id, kind)) = marked {
            written.push(Report {
                id,
                ..Report::new(kind, text.to_owned(), stop)
            });
        } else if let Some(last) = written.last_mut().filter(|last| last.text == text) {
            // The answer is this report, taken before the run said why the
            // model stopped. One a steer went on from is not, and reads as
            // complete though it may have been cut off.
            last.stop = stop;
        }
        written
    }
}

/// The text of `message`, if it is a model reply that calls no tool, which
/// its turn ends on unless something makes the turn go on.
fn ending_reply(message: &Message) -> Option<String> {
    message
        .completed_assistant_content()?
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(Some(text.as_str())),
            ContentBlock::ToolCall(_) => Some(None),
            ContentBlock::Image(_) => None,
        })
        .collect()
}
