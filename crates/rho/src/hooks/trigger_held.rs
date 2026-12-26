//! The user's hooks for a trigger that something keeps from running.
//!
//! No session may be open when a trigger is held, so these hooks run in none:
//! the daemon runs them, from the user's hooks file alone.

use std::path::Path;

use rho_protocol::{TriggerHold, TriggerTarget};
use rho_sdk::CancellationToken;

use super::{
    activity::HookOutcome,
    config::{ConfiguredHookEvent, MAX_HOOK_TIMEOUT},
    HookCatalog, HookPipeline, DRAIN_GRACE,
};
use crate::{session_environment::SessionEnvironment, workspace::ProjectTrust};

/// Runs the hooks of `rho_home`'s hooks file, as it is now, for `held`, which
/// keeps the trigger named `trigger` from running, and returns once they
/// ended. Dropped before that, it stops them.
pub(crate) async fn run_for_held_trigger(
    rho_home: &Path,
    environment: SessionEnvironment,
    trigger: &str,
    target: &TriggerTarget,
    held: &TriggerHold,
) {
    let catalog = HookCatalog::discover(
        Some(rho_home),
        /*project_root*/ None,
        ProjectTrust::Untrusted,
    );
    for problem in catalog.problems() {
        tracing::warn!(target: "rho::hooks", "a hook does not run: {problem}");
    }
    let hooks = catalog.matching_configured(ConfiguredHookEvent::TriggerHeld, /*tool*/ None);
    if hooks.is_empty() {
        return;
    }
    let Some(pipeline) = HookPipeline::start(catalog, environment, CancellationToken::new()) else {
        return;
    };
    let engine = std::sync::Arc::clone(pipeline.engine());
    engine.observe_trigger_held(trigger, target, held);
    // Each hook ends by its own timeout before that.
    pipeline.shutdown(MAX_HOOK_TIMEOUT + DRAIN_GRACE).await;
    for activity in engine.activity() {
        // No session's `/hooks` shows these.
        if let HookOutcome::Failed { .. } | HookOutcome::Dropped = activity.outcome {
            tracing::warn!(target: "rho::hooks", trigger, "{activity}");
        }
    }
}

#[cfg(test)]
#[path = "trigger_held_tests.rs"]
mod tests;
