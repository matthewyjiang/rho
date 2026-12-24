//! How a turn ended, and the row that says so under it.

use std::time::Duration;

use rho_protocol::{AnswerStop, JobState, PastEnd, TurnId, TurnOutcome};

use super::{
    daemon_events::Rest,
    elapsed::format_elapsed,
    types::{AssistantEntry, Entry},
    App,
};
use crate::subagent::{format_elapsed_secs, RunState, RunStatus};

/// How a turn ended, for the person to tell a whole reply from a cut one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TurnEnd {
    /// It answered.
    Worked,
    /// Someone stopped it, or the daemon stopped under it.
    Stopped,
    /// It failed, or ran out of time; an error row above says why.
    Failed,
    /// It ran out of time, with no error row above, once read back.
    TimeLimit,
    /// The provider's content filter stopped its answer.
    Refused,
    /// Its answer was cut off at the provider's output token limit.
    TokenLimit,
    /// It used its model steps before it answered.
    StepLimit,
}

impl TurnEnd {
    /// The end `outcome` tells; `None` for one this rho does not know.
    pub(super) fn of(outcome: &TurnOutcome) -> Option<Self> {
        match outcome {
            TurnOutcome::Answered { stop, .. } => Some(match stop {
                AnswerStop::MaxTokens => Self::TokenLimit,
                AnswerStop::Refusal => Self::Refused,
                // `Unknown`, or a stop a newer daemon sends, still answered.
                _ => Self::Worked,
            }),
            TurnOutcome::MaxSteps { .. } => Some(Self::StepLimit),
            TurnOutcome::Cancelled => Some(Self::Stopped),
            TurnOutcome::TimedOut { .. } | TurnOutcome::Failed { .. } => Some(Self::Failed),
            _ => None,
        }
    }

    /// The end a saved turn had, when it is one to show: not for one that
    /// answered, nor for one this rho does not know.
    fn of_past(end: PastEnd) -> Option<Self> {
        match end {
            PastEnd::Refused => Some(Self::Refused),
            PastEnd::TokenLimit => Some(Self::TokenLimit),
            PastEnd::StepLimit => Some(Self::StepLimit),
            PastEnd::Stopped => Some(Self::Stopped),
            PastEnd::TimedOut => Some(Self::TimeLimit),
            PastEnd::Failed => Some(Self::Failed),
            _ => None,
        }
    }

    /// The end a turn at rest `rest` had, when the daemon told no more.
    pub(super) fn of_rest(rest: &Rest) -> Option<Self> {
        match rest {
            Rest::Ready => Some(Self::Worked),
            Rest::Interrupted => Some(Self::Stopped),
            Rest::Failed { .. } => Some(Self::Failed),
            Rest::Unfollowed => None,
        }
    }
}

/// The last end a followed session told.
struct ToldEnd {
    turn: TurnId,
    end: TurnEnd,
    /// The rows a replay brought back show its receipt, if it has one.
    shown: bool,
}

/// How a turn a replay brought back ended, for the row that says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PastTurn {
    pub(super) end: TurnEnd,
    /// `None` when the replay does not say how long it ran.
    pub(super) took: Option<Duration>,
}

/// How the turns of a followed session ended, so each closes with one
/// receipt: under the rows a reset replays, or as the turn comes to rest.
#[derive(Default)]
pub(super) struct TurnEnds {
    last: Option<ToldEnd>,
    /// Whether the replay told how a saved turn ended, and so tells of them
    /// all, and no turn started since: a turn's end that comes now is told.
    saved_told: bool,
}

impl TurnEnds {
    /// Notes that a turn is under way.
    pub(super) fn started(&mut self) {
        self.saved_told = false;
    }

    /// Notes that the saved turn replayed so far ended as `end`, and returns
    /// the row to show, if any.
    pub(super) fn saved(&mut self, end: PastEnd, duration_ms: Option<u64>) -> Option<PastTurn> {
        self.saved_told = true;
        Some(PastTurn {
            end: TurnEnd::of_past(end)?,
            took: duration_ms.map(Duration::from_millis),
        })
    }

    /// Whether an end the replay tells now says nothing new.
    pub(super) fn told(&self) -> bool {
        self.saved_told
    }

    /// Notes that `turn` ended with `outcome`. Returns the row to show at
    /// once when `past`, as it is history a reset replays: the replay does
    /// not say how long the turn ran, so one that answered shows nothing.
    pub(super) fn ended(
        &mut self,
        turn: &TurnId,
        outcome: &TurnOutcome,
        past: bool,
    ) -> Option<PastTurn> {
        let end = TurnEnd::of(outcome)?;
        let told = past && self.saved_told;
        let shows = past && !told && end != TurnEnd::Worked;
        self.last = Some(ToldEnd {
            turn: turn.clone(),
            end,
            shown: shows || told,
        });
        shows.then_some(PastTurn { end, took: None })
    }

    /// The row to show where a reset's replay ends, with the job of `turn`
    /// in `state`: that of a turn the daemon's own stop cut off, which it
    /// tells no outcome of.
    pub(super) fn replayed(&mut self, state: JobState, turn: Option<&TurnId>) -> Option<PastTurn> {
        let turn = turn.filter(|_| state == JobState::Interrupted)?;
        self.last = Some(ToldEnd {
            turn: turn.clone(),
            end: TurnEnd::Stopped,
            shown: true,
        });
        (!self.saved_told).then_some(PastTurn {
            end: TurnEnd::Stopped,
            took: None,
        })
    }

    /// The end `turn`'s receipt says as it rests `rest`; `None` when it
    /// shows already.
    pub(super) fn rested(&self, rest: &Rest, turn: Option<&TurnId>) -> Option<TurnEnd> {
        match &self.last {
            Some(told) if Some(&told.turn) == turn => (!told.shown).then_some(told.end),
            _ => TurnEnd::of_rest(rest),
        }
    }
}

/// The dim line that closes a turn (`Worked for 15.2s`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TurnReceipt {
    pub(super) end: TurnEnd,
    /// How long the turn ran; `None` for one a replay brought back without
    /// saying.
    pub(super) took: Option<Duration>,
    /// Whether Up brought the turn's prompt back as it ended.
    pub(super) up_recalls_prompt: bool,
}

impl TurnReceipt {
    #[cfg(test)]
    pub(super) fn worked(took: Duration) -> Self {
        Self {
            end: TurnEnd::Worked,
            took: Some(took),
            up_recalls_prompt: false,
        }
    }

    /// The receipt of a finished subagent run; `None` while it is under way.
    pub(super) fn of_run(status: &RunStatus) -> Option<Self> {
        let end = match status.state {
            RunState::Ok => TurnEnd::Worked,
            RunState::Stopped => TurnEnd::Stopped,
            RunState::Error => TurnEnd::Failed,
            RunState::Queued | RunState::Starting | RunState::Running => return None,
        };
        // Without the time it finished, no one knows how long it ran.
        let took = status
            .finished_at
            .and_then(|finished| status.elapsed_duration(finished));
        Some(Self {
            end,
            took,
            up_recalls_prompt: false,
        })
    }

    pub(super) fn text(self) -> String {
        let (verb, reason) = match self.end {
            TurnEnd::Worked => ("Worked", None),
            TurnEnd::Stopped => ("Stopped", None),
            TurnEnd::Failed => ("Failed", self.up_recalls_prompt.then_some("↑ to try again")),
            TurnEnd::TimeLimit => ("Failed", Some("time limit")),
            TurnEnd::Refused => ("Stopped", Some("content filter")),
            TurnEnd::TokenLimit => ("Stopped", Some("token limit")),
            TurnEnd::StepLimit => ("Stopped", Some("step limit")),
        };
        let mut text = verb.to_owned();
        if let Some(took) = self.took {
            text += match self.end {
                TurnEnd::Worked => " for ",
                TurnEnd::Stopped
                | TurnEnd::Failed
                | TurnEnd::TimeLimit
                | TurnEnd::Refused
                | TurnEnd::TokenLimit
                | TurnEnd::StepLimit => " after ",
            };
            // Whole seconds come from a clock that counts no finer.
            text += &if took.subsec_nanos() == 0 {
                format_elapsed_secs(took.as_secs())
            } else {
                format_elapsed(took)
            };
        }
        if let Some(reason) = reason {
            text += " · ";
            text += reason;
        }
        text
    }
}

impl App {
    /// Closes the turn that just ended as `end` with its receipt: on its
    /// answer, or for a turn cut off before one, in a row of its own under
    /// whatever it showed last.
    pub(super) fn show_turn_end(&mut self, end: TurnEnd, took: Option<Duration>) {
        let receipt = TurnReceipt {
            end,
            took,
            up_recalls_prompt: end == TurnEnd::Failed && self.up_recalls_turn_prompt(),
        };
        match end {
            TurnEnd::Worked | TurnEnd::Refused | TurnEnd::TokenLimit => {
                self.attach_turn_receipt(receipt);
            }
            TurnEnd::Stopped | TurnEnd::Failed | TurnEnd::TimeLimit | TurnEnd::StepLimit => {
                self.insert_entry(&Entry::Assistant(AssistantEntry::receipt_only(receipt)));
            }
        }
    }

    /// Whether Up in an empty composer brings back the prompt of the turn
    /// under way. It does not for one another client sent, one that failed
    /// before it was saved, which the composer has back already, or while a
    /// queued message comes first. Nor for a turn a replay brought back,
    /// whose prompt the replay does not name.
    fn up_recalls_turn_prompt(&self) -> bool {
        let Some(start) = self.turn.current_turn_start() else {
            return false;
        };
        // The turn's rows, and the one before, as its prompt's row may come
        // just before the turn starts. Later ones are steers.
        let prompt = self
            .history
            .entries()
            .iter()
            .skip(start.saturating_sub(1))
            .find_map(|entry| match entry {
                Entry::User(text) => Some(text.trim()),
                _ => None,
            });
        !self.pending.has_follow_ups()
            && prompt.is_some()
            && prompt == self.input_ui.history().last().map(|sent| sent.trim())
    }
}

#[cfg(test)]
#[path = "turn_end_tests.rs"]
mod tests;
