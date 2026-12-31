//! A `model` change to a loaded Rho session, which hands the conversation
//! off when it changes the model of a conversation already under way (see
//! `session_runtime/handoff.rs`).
//!
//! Clients see the handoff as it runs (`sessions/handoff.rs`). Only a
//! completed one switches the model; one that fails or is cancelled
//! answers the change with `HandoffFailed` and leaves the session on its
//! model, with its history as it was. Queued changes apply one at a time,
//! and a handoff leaves nothing to hand off until a model replies, so
//! A→B→C sent during a turn writes one summary.

use rho_protocol::{self as wire, ErrorCode, RpcError};

use super::super::turn::UNSAVED_COMPACTION;
use super::{model_selection, setting_error, Applied};
use crate::app::daemon_host::sessions::{cost, LoadedSession};
use rho_sessions::app::session_runtime::{
    ModelSwitch, SessionRuntime, UnplannedHandoff, UnsavedCompaction,
};
use rho_sessions::{config::Config, display_transcript::side_label};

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
    session
        .check_channel_model(&change.model.provider)
        .map_err(|why| RpcError::new(ErrorCode::InvalidParams, why))?;
    let (selection, origin) = model_selection(runtime, change.model, change.auth, config, auths)?;
    let switch = runtime
        .prepare_model_switch(&selection, origin, config)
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
    let applied = hand_off_and_install(session, runtime, switch, setup, config).await;
    // Even after a failure: a switch whose settings could not be saved
    // still moved the session to the model.
    report_context(session, runtime).await;
    applied
}

/// Hands the conversation off if `switch` needs it, then installs it.
async fn hand_off_and_install(
    session: &LoadedSession,
    runtime: &mut SessionRuntime,
    switch: ModelSwitch,
    setup: bool,
    config: &Config,
) -> Result<Applied, RpcError> {
    // Refused while a compaction is not saved, which a daemon session
    // recovers from as a refused prompt does.
    let planned = runtime
        .planned_handoff(&switch, config)
        .await
        .map_err(|error| match error {
            UnplannedHandoff::Unsaved(UnsavedCompaction) => RpcError::new(
                ErrorCode::HandoffFailed,
                format!("could not switch the model: {UNSAVED_COMPACTION}"),
            ),
            UnplannedHandoff::Settings(error) => RpcError::new(
                ErrorCode::InternalError,
                format!("could not switch the model: {error:#}"),
            ),
        })?;
    let Some(planned) = planned else {
        return install(runtime, switch, setup);
    };
    let handoff = planned.handoff().clone();
    let current = runtime.current_model();
    super::super::handoff::run_change(session, runtime, planned, config).await?;
    // The provider and prompt were built before the summary, so only the
    // session refusing them, or saving the settings, is left to fail here.
    install(runtime, switch, setup).map_err(|mut error| {
        // Only saving the settings fails once the session left `from`, and
        // that error already says the model changed.
        let now = runtime.current_model();
        if (&now.provider, &now.model) == (&current.provider, &current.model) {
            let from = rho_providers::provider::model_reference(&now.provider, &now.model);
            // The handoff's node records the settings it switched to; the
            // newest node records what the session runs on instead, so a
            // reopen keeps it on `from`, as this answer says.
            if let Err(saved) = runtime.save_state() {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::configure::handoff",
                    error = format!("{saved:#}"),
                    "could not save the session's settings after a failed switch"
                );
            }
            error.message = format!(
                "handed off to {} but could not switch to it: {}; still on {from}",
                side_label(&handoff.to),
                error.message,
            );
        }
        error
    })
}

/// Tells `session`'s clients how full the context is for the model it runs
/// on now, which has its own window and may have its own system prompt. A
/// session that has reported no usage yet still reports none.
async fn report_context(session: &LoadedSession, runtime: &SessionRuntime) {
    // First, so that session's turns report against this model's window.
    let usage = session.live().context_usage(
        runtime.configured_context_window(),
        runtime.context_estimate(),
    );
    if session.feed.live().usage.is_none() {
        return;
    }
    let usage = cost::priced(vec![usage], &session.id).await;
    session.feed.publish(usage);
}

/// Installs `switch` on `runtime`. Outside setup, report a switch to,
/// between or away from model prompt files.
pub(super) fn install(
    runtime: &mut SessionRuntime,
    switch: ModelSwitch,
    setup: bool,
) -> Result<Applied, RpcError> {
    let moved = !setup && switch.changes_model();
    let had_file = runtime.has_model_prompt_file();
    runtime.apply_model_switch(switch).map_err(setting_error)?;
    let notice = if moved && (had_file || runtime.has_model_prompt_file()) {
        runtime.model_prompt_notice()
    } else {
        None
    };
    Ok(Applied::Setting { notice })
}

#[cfg(test)]
#[path = "configure_handoff_tests.rs"]
mod tests;
