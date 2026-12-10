//! The reasoning levels a session's model takes, which
//! [`crate::app::session_runtime::SessionRuntime::set_reasoning_level`]
//! applies, and their wire spelling.

use rho_protocol as wire;
use rho_providers::{
    model::{models_dev::cached_reasoning_capabilities, ReasoningCapabilities},
    reasoning::ReasoningLevel,
};

use crate::app::session_runtime::CurrentModel;

/// The reasoning choices of `model`, at `current`: every level the catalog
/// lists for it (all of them when the catalog does not know, or no model is
/// set up), lowest first, or `None` when its reasoning is not configurable,
/// so hosts do not render a one-entry picker that can never change.
pub(super) fn reasoning_options(
    model: Option<&CurrentModel>,
    current: ReasoningLevel,
) -> Option<wire::ReasoningOptions> {
    let capabilities = model.map_or_else(ReasoningCapabilities::default, |model| {
        cached_reasoning_capabilities(&model.provider, &model.model)
    });
    match capabilities {
        ReasoningCapabilities::NotConfigurable => None,
        ReasoningCapabilities::Unknown | ReasoningCapabilities::Levels(_) => {
            Some(wire::ReasoningOptions {
                current: reasoning_to_wire(current),
                available: capabilities
                    .selectable_levels(&ReasoningLevel::ALL, Some(current))
                    .into_iter()
                    .map(reasoning_to_wire)
                    .collect(),
            })
        }
    }
}

/// The levels a model picker lists for `provider`'s `model`: those
/// [`reasoning_options`] offers once a session runs on it at one of them,
/// or none when its reasoning is not configurable.
pub(super) fn model_reasoning_levels(provider: &str, model: &str) -> Vec<wire::ReasoningLevel> {
    cached_reasoning_capabilities(provider, model)
        .selectable_levels(&ReasoningLevel::ALL, /*current*/ None)
        .into_iter()
        .map(reasoning_to_wire)
        .collect()
}

pub(crate) fn reasoning_to_wire(level: ReasoningLevel) -> wire::ReasoningLevel {
    match level {
        ReasoningLevel::Off => wire::ReasoningLevel::Off,
        ReasoningLevel::Minimal => wire::ReasoningLevel::Minimal,
        ReasoningLevel::Low => wire::ReasoningLevel::Low,
        ReasoningLevel::Medium => wire::ReasoningLevel::Medium,
        ReasoningLevel::High => wire::ReasoningLevel::High,
        ReasoningLevel::Xhigh => wire::ReasoningLevel::Xhigh,
        ReasoningLevel::Max => wire::ReasoningLevel::Max,
    }
}

/// The level `level` names, or `None` for one this rho does not know, such
/// as one a newer daemon or client sends. Frontends use this for display.
pub(crate) fn reasoning_from_wire(level: wire::ReasoningLevel) -> Option<ReasoningLevel> {
    match level {
        wire::ReasoningLevel::Off => Some(ReasoningLevel::Off),
        wire::ReasoningLevel::Minimal => Some(ReasoningLevel::Minimal),
        wire::ReasoningLevel::Low => Some(ReasoningLevel::Low),
        wire::ReasoningLevel::Medium => Some(ReasoningLevel::Medium),
        wire::ReasoningLevel::High => Some(ReasoningLevel::High),
        wire::ReasoningLevel::Xhigh => Some(ReasoningLevel::Xhigh),
        wire::ReasoningLevel::Max => Some(ReasoningLevel::Max),
        // `Unknown`, and any level a later protocol minor adds.
        _ => None,
    }
}

#[cfg(test)]
#[path = "reasoning_tests.rs"]
mod tests;
