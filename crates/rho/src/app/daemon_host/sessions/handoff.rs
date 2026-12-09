//! A loaded Rho session's handoffs as its clients see them (see
//! `session_runtime/handoff.rs`): a compaction whose start carries the
//! trigger `handoff`, its `handoff` event, then its end, with the `handoff`
//! again, now with its summary, before a completion.
//!
//! A `model` change runs one before it switches (`configure_handoff.rs`),
//! and every turn checks before its first request that the session's model
//! reads all of the history ([`before_turn`]), so no turn starts on history
//! its model would be sent only part of.

use super::{turn::DaemonView, LoadedSession};
use crate::app::{
    session_events::CompactionEnd,
    session_runtime::{PlannedHandoff, PromptScope, SessionRuntime, UnsavedCompaction},
};
use crate::{config::Config, display_transcript::side_label};

/// Why a handoff did not complete.
pub(super) enum NotHandedOff {
    Cancelled,
    Failed {
        /// What failed, with the typed errors that say how in its chain.
        error: anyhow::Error,
        /// Why, as clients see it on the compaction.
        shown: String,
    },
}

impl NotHandedOff {
    /// Why, for people.
    pub(super) fn why(&self) -> &str {
        match self {
            Self::Cancelled => "it was cancelled",
            Self::Failed { shown, .. } => shown,
        }
    }
}

/// Runs `planned` within `prompt`, telling the session's clients as it
/// goes, and saves what it compacted to the transcript a reset replays.
pub(super) async fn run(
    session: &LoadedSession,
    runtime: &mut SessionRuntime,
    prompt: &PromptScope,
    planned: PlannedHandoff,
    config: &Config,
) -> Result<(), NotHandedOff> {
    let handoff = planned.handoff().clone();
    let started = session.live().handoff_started(handoff.clone());
    session.feed.publish(started);
    let result = runtime.hand_off(prompt, planned, config).await;
    // A handoff that did not complete left the prefix as it was.
    if let (Ok(Some(_)), Some(keep)) = (&result, &session.cache_warm) {
        keep.prefix_rewritten();
    }
    let (end, refusal) = match result {
        Ok(Some(ref saved)) => (
            CompactionEnd::HandedOff {
                outcome: &saved.outcome,
                // `hand_off` always saves its handoff; the planned one, which
                // lacks the summary, is only a fallback.
                handoff: saved.handoff.clone().unwrap_or_else(|| handoff.clone()),
            },
            None,
        ),
        Ok(None) => (CompactionEnd::Cancelled, Some(NotHandedOff::Cancelled)),
        Err(error) => {
            let shown = super::turn::client_error(session, runtime, &error).message;
            (
                CompactionEnd::Failed(shown.clone()),
                Some(NotHandedOff::Failed { error, shown }),
            )
        }
    };
    let ended = session.live().compaction_ended(end);
    let ended = super::cost::priced(ended, &session.id).await;
    session.feed.publish(ended);
    match refusal {
        None => {
            super::turn::save_transcript(session, runtime);
            Ok(())
        }
        Some(why) => Err(why),
    }
}

/// Whether a turn may send its first request, once [`before_turn`] ran.
pub(super) enum Gate {
    /// Its model reads all of the history.
    Open,
    /// Its prompt was cancelled while the history was handed off.
    Cancelled,
}

/// Hands off, within the turn's `prompt`, history the session's model
/// cannot read before the turn sends its first request, from the model
/// that wrote it to the session's (see
/// [`SessionRuntime::unreadable_handoff`]). One that fails fails the turn,
/// its prompt not sent, rather than start it on history its model would be
/// sent only part of.
///
/// The prompt's sender is answered before the summary is written, as a
/// turn waiting for capacity answers it, so its client follows the turn,
/// and can cancel it, while the handoff runs. The handoff counts toward
/// the prompt's time limit.
pub(super) async fn before_turn(
    view: &mut DaemonView,
    runtime: &mut SessionRuntime,
    prompt: &PromptScope,
    config: &Config,
) -> anyhow::Result<Gate> {
    let planned = match runtime.unreadable_handoff(config).await {
        Ok(Some(planned)) => planned,
        Ok(None) => return Ok(Gate::Open),
        // `begin_prompt` refuses first; kept for a turn that skipped it.
        Err(UnsavedCompaction) => anyhow::bail!(super::turn::UNSAVED_COMPACTION),
    };
    view.accepted();
    let to = side_label(&planned.handoff().to);
    match run(&view.session, runtime, prompt, planned, config).await {
        Ok(()) => Ok(Gate::Open),
        Err(NotHandedOff::Cancelled) => Ok(Gate::Cancelled),
        Err(NotHandedOff::Failed { error, .. }) => Err(error.context(format!(
            "could not hand off to {to}; the prompt was not sent"
        ))),
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
