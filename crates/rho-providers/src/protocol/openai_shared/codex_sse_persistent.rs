//! Hosted clock activity and native replay for Responses persistent turns.
use super::{emit_hosted_activity, CodexSseState, ModelError, ModelEvent};

/// `incomplete_details.reason` when a persistent reasoning turn runs out of
/// time before the model starts its next step; also the `error_type` the turn
/// fails with.
pub(crate) const REASONING_DEADLINE_EXCEEDED: &str = "reasoning_deadline_exceeded";

/// Output item carrying a persistent turn's deadline (`reason`: `activated`,
/// `turn_start`, or `updated`).
pub(crate) const REASONING_DEADLINE_ITEM: &str = "reasoning_deadline";

/// Output item types replayed verbatim on later requests: encrypted reasoning,
/// and the timing items of a persistent reasoning turn, which a storeless
/// request must send back in order.
const REPLAYED_OUTPUT_ITEM_TYPES: &[&str] = &[
    "reasoning",
    REASONING_DEADLINE_ITEM,
    "current_time_reminder",
    "clock_call",
    "clock_call_output",
];

pub(super) fn is_replayed_output_item(item: &serde_json::Value) -> bool {
    item.get("type")
        .and_then(|value| value.as_str())
        .is_some_and(|kind| REPLAYED_OUTPUT_ITEM_TYPES.contains(&kind))
}

/// Shows a persistent turn's hosted clock check, with the time it read.
pub(super) fn emit_clock_activity(
    item: &serde_json::Value,
    state: &mut CodexSseState,
    on_event: &mut Option<&mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send)>,
) -> Result<(), ModelError> {
    if item.get("type").and_then(|value| value.as_str()) != Some("clock_call_output") {
        return Ok(());
    }
    let detail = item
        .get("output")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    emit_hosted_activity(
        item,
        ModelEvent::HostedToolActivity {
            name: "clock".into(),
            detail,
        },
        state,
        on_event,
    )
}
