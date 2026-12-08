//! A `model` change to a loaded Rho session, which hands the conversation
//! off when it changes the model of a conversation already under way (see
//! `session_runtime/handoff.rs`).
//!
//! Clients see the handoff as it runs: a compaction whose start carries
//! the trigger `handoff`, its `handoff` event, then its end. Only a
//! completed one switches the model; one that fails or is cancelled
//! answers the change with `HandoffFailed` and leaves the session on its
//! model, with its history as it was. Queued changes apply one at a time,
//! and a handoff leaves nothing to hand off until a model replies, so
//! A→B→C sent during a turn writes one summary.

use rho_protocol::{self as wire, ErrorCode, RpcError};

use super::super::turn::UNSAVED_COMPACTION;
use super::{model_selection, setting_error, Applied};
use crate::app::{
    daemon_host::sessions::LoadedSession,
    session_events::CompactionEnd,
    session_runtime::{ModelSwitch, PlannedHandoff, SessionRuntime, UnsavedCompaction},
};
use crate::{config::Config, display_transcript::side_label};

/// A `model` change, as [`wire::SessionChange::Model`] asks for it.
pub(super) struct ModelChange<'a> {
    pub(super) model: &'a wire::ModelRef,
    /// The auth profile it names, if any; otherwise one in the session's
    /// auths.
    pub(super) auth: Option<&'a str>,
    /// Whether it sets the session up rather than switching it, so it
    /// reports no prompt file.
    pub(super) setup: bool,
}

/// Switches `runtime` as `change` asks, with an auth in `auths` unless it
/// names one, handing the conversation off first when the switch needs it.
pub(super) async fn switch_model(
    session: &LoadedSession,
    runtime: &mut SessionRuntime,
    change: ModelChange<'_>,
    config: &Config,
    auths: &[String],
) -> Result<Applied, RpcError> {
    let selection = model_selection(runtime, change.model, change.auth, auths)?;
    let switch = runtime
        .prepare_model_switch(&selection, config)
        .await
        .map_err(setting_error)?;
    switch_to(session, runtime, switch, change.setup, config).await
}

/// [`switch_model`] once the switch is prepared.
async fn switch_to(
    session: &LoadedSession,
    runtime: &mut SessionRuntime,
    switch: ModelSwitch,
    setup: bool,
    config: &Config,
) -> Result<Applied, RpcError> {
    // Refused while a compaction is not saved, which a daemon session
    // recovers from as a refused prompt does.
    let planned = runtime
        .planned_handoff(&switch)
        .map_err(|UnsavedCompaction| {
            RpcError::new(
                ErrorCode::HandoffFailed,
                format!("could not switch the model: {UNSAVED_COMPACTION}"),
            )
        })?;
    let Some(planned) = planned else {
        return install(runtime, switch, setup);
    };
    let handoff = planned.handoff().clone();
    hand_off(session, runtime, planned, config).await?;
    // The provider and prompt were built before the summary, so only the
    // session refusing them, or saving the settings, is left to fail here.
    install(runtime, switch, setup).map_err(|mut error| {
        // Only saving the settings fails once the session left `from`, and
        // that error already says the model changed.
        let current = runtime.current_model();
        let still_on_from = handoff.from.model.as_ref().is_some_and(|model| {
            (&model.provider, &model.model) == (&current.provider, &current.model)
        });
        if still_on_from {
            // The handoff's node records the settings it switched to; the
            // newest node records what the session runs on instead, so a
            // reopen keeps it on `from`, as this answer says.
            if let Err(saved) = runtime.save_state() {
                tracing::warn!(
                    error = format!("{saved:#}"),
                    "could not save the session's settings after a failed switch"
                );
            }
            error.message = format!(
                "handed off to {} but could not switch to it: {}; still on {}",
                side_label(&handoff.to),
                error.message,
                side_label(&handoff.from)
            );
        }
        error
    })
}

/// Installs `switch` on `runtime`, telling clients which prompt file it
/// now runs on unless the change was `setup`.
pub(super) fn install(
    runtime: &mut SessionRuntime,
    switch: ModelSwitch,
    setup: bool,
) -> Result<Applied, RpcError> {
    // The prompt follows the model alone: a change that kept the model has
    // no other prompt file to report.
    let moved = !setup && switch.changes_model();
    runtime.apply_model_switch(switch).map_err(setting_error)?;
    Ok(Applied::Setting {
        notice: moved.then(|| runtime.model_prompt_notice()).flatten(),
    })
}

/// Runs `planned`, telling the session's clients as it goes, and saves
/// what it compacted to the transcript a reset replays.
async fn hand_off(
    session: &LoadedSession,
    runtime: &mut SessionRuntime,
    planned: PlannedHandoff<'_>,
    config: &Config,
) -> Result<(), RpcError> {
    let handoff = planned.handoff().clone();
    let started = session.live().handoff_started(handoff.clone());
    session.feed.publish(started);
    let result = runtime.hand_off(planned, config).await;
    // A handoff that did not complete left the prefix as it was.
    if let (Ok(Some(_)), Some(keep)) = (&result, &session.cache_warm) {
        keep.prefix_rewritten();
    }
    // Why the change is refused, which clients see on the compaction too.
    let (end, refusal) = match &result {
        Ok(Some(saved)) => (
            CompactionEnd::HandedOff {
                outcome: &saved.outcome,
                // `hand_off` always saves its handoff; the planned one, which
                // lacks the summary, is only a fallback.
                handoff: saved.handoff.clone().unwrap_or_else(|| handoff.clone()),
            },
            None,
        ),
        Ok(None) => (
            CompactionEnd::Cancelled,
            Some("it was cancelled".to_owned()),
        ),
        Err(error) => {
            let message = super::super::turn::client_error(session, runtime, error).message;
            (CompactionEnd::Failed(message.clone()), Some(message))
        }
    };
    let ended = session.live().compaction_ended(end);
    let ended = super::super::cost::priced(ended, &session.id).await;
    session.feed.publish(ended);
    match refusal {
        None => {
            super::super::turn::save_transcript(session, runtime);
            Ok(())
        }
        Some(why) => Err(RpcError::new(
            ErrorCode::HandoffFailed,
            format!(
                "could not hand off to {}: {why}; still on {}",
                side_label(&handoff.to),
                side_label(&handoff.from)
            ),
        )),
    }
}

#[cfg(test)]
#[path = "configure_handoff_tests.rs"]
mod tests;
