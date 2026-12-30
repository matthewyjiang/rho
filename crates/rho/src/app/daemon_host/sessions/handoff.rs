//! A loaded Rho session's handoffs as its clients see them (see
//! `session_runtime/handoff.rs`): a compaction whose start carries the
//! trigger `handoff`, its `handoff` event, then its end, with the `handoff`
//! again, now with its summary, before a completion. A quiet session's (see
//! `cache_warm/quiet.rs`) is an `automatic` compaction instead.
//!
//! A `model` change runs one before it switches (`configure_handoff.rs`),
//! every turn checks before its first request that the session's model
//! reads all of the history ([`before_turn`]), so no turn starts on history
//! its model would be sent only part of, and `/handoff` runs one to the
//! session's own model ([`command`]).

use rho_protocol as wire;
use rho_sdk::UserInput;

use super::{
    turn::{DaemonView, NotAccepted},
    LoadedSession,
};
use rho_sessions::app::{
    session_events::CompactionEnd,
    session_runtime::{
        CommandRejected, InsertedMessage, PlannedHandoff, PromptScope, SavedCompaction,
        SessionRuntime, UnsavedCompaction,
    },
};
use rho_sessions::{config::Config, display_transcript::side_label};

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
/// Returns the context before and after it.
pub(super) async fn run(
    session: &LoadedSession,
    runtime: &mut SessionRuntime,
    prompt: &PromptScope,
    planned: PlannedHandoff,
    config: &Config,
) -> Result<wire::CompactionCounts, NotHandedOff> {
    let started = if planned.is_quiet_compaction() {
        session
            .live()
            .compaction_started(wire::CompactionTrigger::Automatic)
    } else {
        session.live().handoff_started(planned.handoff().clone())
    };
    session.feed.publish(started);
    let result = runtime.hand_off(prompt, planned, config).await;
    // A handoff that did not complete left the prefix as it was.
    if let (Ok(Some(_)), Some(keep)) = (&result, &session.cache_warm) {
        keep.prefix_rewritten();
    }
    let notice = result
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .and_then(SavedCompaction::notice);
    let (end, done) = match result {
        Ok(Some(ref saved)) => (
            match saved.handoff.clone() {
                Some(handoff) => CompactionEnd::HandedOff {
                    outcome: &saved.outcome,
                    handoff,
                },
                None => CompactionEnd::Completed(&saved.outcome),
            },
            Ok(rho_sessions::compaction::outcome_counts(&saved.outcome)),
        ),
        Ok(None) => (CompactionEnd::Cancelled, Err(NotHandedOff::Cancelled)),
        Err(error) => {
            let shown = super::turn::client_error(session, runtime, &error).message;
            (
                CompactionEnd::Failed(shown.clone()),
                Err(NotHandedOff::Failed { error, shown }),
            )
        }
    };
    let mut ended = session.live().compaction_ended(end);
    ended.extend(notice);
    let ended = super::cost::priced(ended, &session.id).await;
    session.feed.publish(ended);
    if done.is_ok() {
        super::turn::save_transcript(session, runtime);
    }
    done
}

/// Runs `planned`, the handoff a change to the session needs before it
/// applies, between turns, within a prompt of the change's own that the
/// session's cancel reaches. One that does not complete answers the change
/// `HandoffFailed`, the session still on the model it ran on.
pub(super) async fn run_change(
    session: &LoadedSession,
    runtime: &mut SessionRuntime,
    planned: PlannedHandoff,
    config: &Config,
) -> Result<(), wire::RpcError> {
    let to = side_label(&planned.handoff().to);
    // The model the session runs on, which a handoff from history another
    // model wrote does not name.
    let current = runtime.current_model();
    let from = rho_providers::provider::model_reference(&current.provider, &current.model);
    let prompt = runtime.begin_change();
    run(session, runtime, &prompt, planned, config)
        .await
        .map(drop)
        .map_err(|not| {
            wire::RpcError::new(
                wire::ErrorCode::HandoffFailed,
                format!("could not hand off to {to}: {}; still on {from}", not.why()),
            )
        })
}

/// Whether a turn may send its first request, once [`before_turn`] ran.
pub(super) enum Gate {
    /// Its model reads all of the history.
    Open,
    /// Its prompt was cancelled while the history was handed off, or refused
    /// before, as the daemon stops.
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
    match view.accept() {
        Ok(()) => {}
        Err(NotAccepted::Cancelled) => return Ok(Gate::Cancelled),
        Err(NotAccepted::Unsaved(error)) => return Err(error),
    }
    let to = side_label(&planned.handoff().to);
    match run(&view.session, runtime, prompt, planned, config).await {
        Ok(_) => Ok(Gate::Open),
        Err(NotHandedOff::Cancelled) => Ok(Gate::Cancelled),
        Err(NotHandedOff::Failed { error, .. }) => Err(error.context(format!(
            "could not hand off to {to}; the prompt was not sent"
        ))),
    }
}

/// Runs `/handoff` within `prompt`: the session's model starts over from a
/// full summary, with no verbatim tail, `instructions` saying what it
/// should focus on. Clients see the command, `display`, then the handoff as
/// a model switch shows one, then what it did as an agent message, which
/// the turn answers with too. Neither message is saved, as for `/compact`:
/// a reload replays the handoff alone. With nothing to hand off, as right
/// after a handoff, the prompt is refused before it begins.
pub(super) async fn command(
    runtime: &mut SessionRuntime,
    view: &mut DaemonView,
    prompt: &PromptScope,
    display: &UserInput,
    instructions: Option<String>,
    config: &Config,
) -> anyhow::Result<super::turn::Ran> {
    let planned = match runtime.restart_handoff(instructions, config).await {
        Ok(Some(planned)) => planned,
        Ok(None) => anyhow::bail!(CommandRejected(
            "could not hand off: nothing to hand off yet".into()
        )),
        Err(UnsavedCompaction) => anyhow::bail!(super::turn::UNSAVED_COMPACTION),
    };
    let to = side_label(&planned.handoff().to);
    let shown = [view
        .session
        .live()
        .shown_prompt(display, &InsertedMessage::Unreplayed)];
    view.inserted(&shown);
    view.session.feed.publish(shown);
    // Nothing refuses the command from here on; the prompt's request need
    // not wait for the summary.
    view.began();
    let counts = match run(&view.session, runtime, prompt, planned, config).await {
        Ok(counts) => counts,
        Err(NotHandedOff::Cancelled) => return Ok(super::turn::Ran::Cancelled),
        // A failure's error reaches clients again, redacted, in the turn's
        // end.
        Err(NotHandedOff::Failed { error, .. }) => {
            return Err(error.context(format!("could not hand off to {to}")))
        }
    };
    let text = rho_sessions::compaction::handoff_summary(&to, &counts);
    let reply = view
        .session
        .live()
        .shown_reply(&InsertedMessage::Unreplayed, text.clone());
    view.session.feed.publish([reply]);
    Ok(super::turn::Ran::Completed(wire::TurnOutcome::Answered {
        text,
        stop: wire::AnswerStop::Command,
    }))
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
