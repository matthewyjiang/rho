//! How a [`PeerNotice`] reads: the state its summary line names, what
//! that line adds, and its card's label, tone and outcome.

use rho_protocol::{
    display::{NotificationOutcome, NotificationTone},
    AnswerStop,
};

use super::{detail_line, shown, PeerEvent, PeerNotice, PeerTurnEnd};
use crate::{
    app::{peer_sessions::Unlinker, starter_report::ReportKind},
    usage::CONTENT_FILTERED,
};
use rho_other_agents::subagent::format_elapsed_secs;

/// How a notice reads ([`PeerNotice::reading`]).
pub(super) struct Reading {
    /// The session's state, as `sessions wait` names it.
    pub(super) state: &'static str,
    /// What the summary line adds to the state.
    pub(super) said: String,
    /// The card's label, ahead of the session's name.
    pub(super) label: &'static str,
    pub(super) tone: NotificationTone,
    /// The outcome of the card's one item.
    pub(super) outcome: NotificationOutcome,
}

impl PeerNotice {
    /// The final answer, last reply or error the turn ended with, or the
    /// note of the session that passed a question up, if any.
    pub(super) fn text(&self) -> Option<&str> {
        match &self.event {
            PeerEvent::TurnEnded(
                PeerTurnEnd::Answered { answer: text, .. }
                | PeerTurnEnd::StepLimit { reply: text }
                | PeerTurnEnd::Failed { error: text },
            )
            | PeerEvent::Unreported { answer: text } => {
                Some(text.as_str()).filter(|text| !text.trim().is_empty())
            }
            PeerEvent::WaitingForInput {
                passed_up: Some(passed),
                ..
            } => passed.note.as_deref().filter(|text| !text.is_empty()),
            PeerEvent::TurnEnded(
                PeerTurnEnd::Cancelled | PeerTurnEnd::TimedOut { .. } | PeerTurnEnd::Interrupted,
            )
            | PeerEvent::WaitingForInput {
                passed_up: None, ..
            }
            | PeerEvent::StoppedAsking { .. }
            | PeerEvent::QueueHeld { .. }
            | PeerEvent::Held
            | PeerEvent::Restarted { .. }
            | PeerEvent::Detached { .. } => None,
        }
    }

    /// The session whose output [`Self::text`] quotes: the one the notice
    /// is of, but for a question passed up, whose note is its passer's.
    pub(super) fn quoted_from(&self) -> String {
        match &self.event {
            PeerEvent::WaitingForInput {
                passed_up: Some(passed),
                ..
            } => shown(&passed.by).to_owned(),
            PeerEvent::TurnEnded(_)
            | PeerEvent::WaitingForInput {
                passed_up: None, ..
            }
            | PeerEvent::Unreported { .. }
            | PeerEvent::StoppedAsking { .. }
            | PeerEvent::QueueHeld { .. }
            | PeerEvent::Held
            | PeerEvent::Restarted { .. }
            | PeerEvent::Detached { .. } => self.shown(),
        }
    }

    /// The report of a session that reports to its starter that the notice
    /// carries, if it carries one.
    pub(super) fn report(&self) -> Option<ReportKind> {
        match self.event {
            PeerEvent::TurnEnded(PeerTurnEnd::Answered { report, .. }) => report,
            PeerEvent::TurnEnded(
                PeerTurnEnd::StepLimit { .. }
                | PeerTurnEnd::Failed { .. }
                | PeerTurnEnd::Cancelled
                | PeerTurnEnd::TimedOut { .. }
                | PeerTurnEnd::Interrupted,
            )
            | PeerEvent::WaitingForInput { .. }
            | PeerEvent::Unreported { .. }
            | PeerEvent::StoppedAsking { .. }
            | PeerEvent::QueueHeld { .. }
            | PeerEvent::Held
            | PeerEvent::Restarted { .. }
            | PeerEvent::Detached { .. } => None,
        }
    }

    /// How the notice reads, in its summary line and on its card.
    pub(super) fn reading(&self) -> Reading {
        use NotificationOutcome as Outcome;
        use NotificationTone::{Accent, Error, Success, Warning};
        use PeerEvent::{
            Detached, Held, QueueHeld, Restarted, StoppedAsking, TurnEnded, Unreported,
            WaitingForInput,
        };
        match &self.event {
            WaitingForInput {
                request,
                ask,
                passed_up,
            } => Reading {
                state: "waiting_for_input",
                said: format!(
                    ", for an answer to \"{}\" (input request {request}{}; it may have been \
                     answered since; {})",
                    detail_line(ask),
                    passed_up
                        .as_ref()
                        .map_or_else(String::new, |passed| format!(
                            ", passed up to you by session {}, which left it unanswered",
                            shown(&passed.by)
                        )),
                    match &self.from {
                        // A question of another machine's is never passed up.
                        Some(from) => format!(
                            "if you don't answer it, it waits for the user on {}",
                            from.name
                        ),
                        None => "if you don't answer it this turn, it goes up to the session \
                                 that started you if you report to one, else to the user"
                            .to_owned(),
                    },
                ),
                label: "Waiting for an answer",
                tone: Warning,
                outcome: Outcome::Question,
            },
            TurnEnded(PeerTurnEnd::Answered {
                stop: AnswerStop::MaxTokens,
                report,
                ..
            }) => Reading {
                state: "completed",
                said: format!(
                    "{}, its answer cut off at the model's output limit",
                    reporting(*report)
                ),
                label: "Cut off",
                tone: Warning,
                outcome: Outcome::CutOff,
            },
            TurnEnded(PeerTurnEnd::Answered {
                stop: AnswerStop::Refusal,
                report,
                ..
            }) => Reading {
                state: "completed",
                said: format!("{}, but {}", reporting(*report), CONTENT_FILTERED),
                label: "Refused",
                tone: Warning,
                outcome: Outcome::Refused,
            },
            // Told as it is, not left to the stop of a session that never
            // called for a report: news may still wake this one, as of the
            // pull request it waits for its starter to merge.
            TurnEnded(PeerTurnEnd::Answered {
                answer,
                report: report @ Some(_),
                ..
            }) if answer.trim().is_empty() => Reading {
                state: "completed",
                said: format!(
                    "{}, but the report is missing: it wrote nothing",
                    reporting(*report)
                ),
                label: "Report missing",
                tone: Warning,
                outcome: Outcome::Unreported,
            },
            // `EndTurn`, `Command`, `Unknown`, and any reason a newer SDK
            // adds, from here on.
            TurnEnded(PeerTurnEnd::Answered {
                report: Some(kind), ..
            }) => {
                let (label, tone) = match kind {
                    ReportKind::Done => ("Done", Success),
                    ReportKind::NeedsDecision => ("Needs a decision", Warning),
                    ReportKind::Blocked => ("Blocked", Error),
                };
                Reading {
                    state: "completed",
                    said: reporting(Some(*kind)),
                    label,
                    tone,
                    outcome: Outcome::Reported,
                }
            }
            TurnEnded(PeerTurnEnd::Answered { report: None, .. }) => Reading {
                state: "completed",
                said: String::new(),
                label: "Completed",
                tone: Success,
                outcome: Outcome::Completed,
            },
            TurnEnded(PeerTurnEnd::StepLimit { .. }) => Reading {
                state: "completed",
                said: " at its step limit, before the model answered".into(),
                label: "Out of steps",
                tone: Warning,
                outcome: Outcome::OutOfSteps,
            },
            TurnEnded(PeerTurnEnd::Failed { .. }) => Reading {
                state: "failed",
                said: String::new(),
                label: "Failed",
                tone: Error,
                outcome: Outcome::Failed,
            },
            TurnEnded(PeerTurnEnd::Cancelled) => Reading {
                state: "cancelled",
                said: String::new(),
                label: "Cancelled",
                tone: Accent,
                outcome: Outcome::Cancelled,
            },
            TurnEnded(PeerTurnEnd::TimedOut { timeout_ms }) => Reading {
                state: "timed_out",
                said: format!(" after {}", format_elapsed_secs(timeout_ms / 1000)),
                label: "Timed out",
                tone: Error,
                outcome: Outcome::TimedOut,
            },
            TurnEnded(PeerTurnEnd::Interrupted) => Reading {
                state: "interrupted",
                said: ", as the daemon stopped".into(),
                label: "Interrupted",
                tone: Accent,
                outcome: Outcome::Interrupted,
            },
            Unreported { .. } => Reading {
                state: "completed",
                said: ", but stopped without reporting: nothing is left to wake it, and its \
                       last turn ended without a report"
                    .into(),
                label: "Stopped without a report",
                tone: Warning,
                outcome: Outcome::Unreported,
            },
            StoppedAsking { ask } => Reading {
                state: "interrupted",
                said: format!(
                    ", but the daemon stopped it while it waited for an answer to its question \
                     \"{}\"; prompt it to carry on, and its question opens again",
                    detail_line(ask)
                ),
                label: "Stopped waiting for an answer",
                tone: Warning,
                outcome: Outcome::Unreported,
            },
            QueueHeld { problem } => Reading {
                state: "held",
                said: match problem {
                    Some(reason) => {
                        format!(
                            ", your message is saved but still queued: {}",
                            detail_line(reason)
                        )
                    }
                    None => ", your message is saved; it waits until the person writes there again"
                        .into(),
                },
                label: "Message held",
                tone: Warning,
                outcome: Outcome::Interrupted,
            },
            Held => Reading {
                state: "interrupted",
                said: ", as the daemon stopped before the turn began; the message is not lost: \
                       it waits in that session's queue and runs after the next one it gets"
                    .into(),
                label: "Message waits",
                tone: Warning,
                outcome: Outcome::Interrupted,
            },
            Restarted { pull_requests } => Reading {
                state: "completed",
                said: format!(
                    ", but the rho daemon restarted since, so it no longer hears of the unmerged \
                     pull requests it watches ({}) until it is prompted",
                    pull_requests.join(", ")
                ),
                label: "Daemon restarted",
                tone: Warning,
                outcome: Outcome::Interrupted,
            },
            Detached { by } => {
                let machine = self.from.as_ref().map_or("its machine", |from| &from.name);
                Reading {
                    state: "detached",
                    said: match by {
                        Unlinker::Peer => format!(
                            ", as {machine} unlinked this machine: nothing more is heard of it here"
                        ),
                        Unlinker::ThisMachine => format!(
                            ", as this machine unlinked {machine}: nothing more is heard of it here"
                        ),
                    },
                    label: "Unlinked",
                    tone: Warning,
                    outcome: Outcome::Interrupted,
                }
            }
        }
    }
}

/// What a summary line, and the label of a quoted text, says of the report a
/// turn made, if it made one.
pub(super) fn reporting(report: Option<ReportKind>) -> String {
    report.map_or_else(String::new, |kind| format!(", reporting {}", kind.as_str()))
}
