//! How the last turn of a session another runtime runs ended, for a replay of
//! the agent's journal, which does not say.

use rho_protocol::{AnswerStop, TurnOutcome};

use crate::app::daemon_host::jobs::{JobRecord, TurnEnd};
use rho_sessions::session::settled_turn::{SettledTurn, TurnEnd as SavedEnd};

/// Whether the last turn of `job` is the last in the agent's journal: one
/// cancelled or refused before it began left nothing there.
pub(super) fn journaled(job: &JobRecord) -> bool {
    job.turn.as_ref().is_none_or(|turn| turn.began)
}

/// How the last turn in the journal of the session `job` runs ended; `None`
/// when the job does not know.
pub(super) fn of_job(job: &JobRecord) -> Option<SettledTurn> {
    let end = job.state.ended().filter(|_| journaled(job))?;
    settled(end, job.outcome.as_ref())
}

/// A turn that ended as `end`, its clients told `outcome`, if any; `None`
/// for an outcome this rho cannot name.
pub(super) fn settled(end: &TurnEnd, outcome: Option<&TurnOutcome>) -> Option<SettledTurn> {
    let saved = match outcome {
        Some(TurnOutcome::Answered { stop, .. }) => match stop {
            AnswerStop::MaxTokens => SavedEnd::TokenLimit,
            AnswerStop::Refusal => SavedEnd::Refused,
            // `Unknown`, or a stop a newer rho recorded, still answered.
            _ => SavedEnd::Completed,
        },
        Some(TurnOutcome::MaxSteps { .. }) => SavedEnd::StepLimit,
        Some(TurnOutcome::Cancelled) => SavedEnd::Cancelled,
        Some(TurnOutcome::TimedOut { .. }) => SavedEnd::TimedOut,
        Some(TurnOutcome::Failed { error }) => {
            return Some(SettledTurn {
                failure: Some(error.clone()),
                ..SavedEnd::Failed.into()
            })
        }
        Some(_) => return None,
        None => match end {
            TurnEnd::Completed => SavedEnd::Completed,
            // The daemon tells no outcome of a turn its own stop, or death,
            // cut off.
            TurnEnd::Cancelled | TurnEnd::Interrupted => SavedEnd::Cancelled,
            TurnEnd::TimedOut { .. } => SavedEnd::TimedOut,
            TurnEnd::Failed(_) => SavedEnd::Failed,
        },
    };
    Some(saved.into())
}

#[cfg(test)]
#[path = "last_turn_tests.rs"]
mod tests;
