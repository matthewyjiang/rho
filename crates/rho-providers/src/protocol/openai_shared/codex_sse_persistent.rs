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

use rho_sdk::provider::PersistentReasoningTurn;
use serde_json::Value;
use std::time::SystemTime;

// NEXT_MAJOR(rho-providers): add a typed reasoning-deadline error to ModelError.
pub(crate) fn expired() -> ModelError {
    ModelError::ProviderReported {
        kind: crate::model::ProviderReportedErrorKind::Timeout,
        error_type: REASONING_DEADLINE_EXCEEDED.into(),
        message: "persistent reasoning deadline reached; send a message to continue".into(),
    }
}

/// The first observed time is binding immediately, but the replay item can
/// be corrected by a later frame. Publish it once at completion.
#[derive(Default)]
pub(super) struct Deadlines(Vec<(SystemTime, Option<usize>, Value)>);

impl Deadlines {
    pub(super) fn observe(
        &mut self,
        turn: &PersistentReasoningTurn,
        frame: &Value,
    ) -> Result<(), ModelError> {
        let index = frame["output_index"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok());
        let items = frame
            .get("item")
            .map(|item| (index, item))
            .into_iter()
            .chain(
                frame["response"]["output"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, item)| (Some(i), item)),
            );
        for (position, item) in items.filter(|(_, item)| item["type"] == REASONING_DEADLINE_ITEM) {
            if frame["type"] == "response.output_item.added" && item["deadline"].is_null() {
                continue;
            }
            let cutoff = item["deadline"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(SystemTime::from)
                .unwrap_or(SystemTime::UNIX_EPOCH);
            turn.shorten_to(cutoff);
            match self.0.iter_mut().find(|(_, index, seen)| {
                fn id(item: &Value) -> Option<&str> {
                    item["id"].as_str().filter(|id| !id.is_empty())
                }
                match (id(seen), id(item)) {
                    (Some(left), Some(right)) => left == right,
                    _ => match (*index, position) {
                        (Some(left), Some(right)) => left == right,
                        _ => seen == item,
                    },
                }
            }) {
                Some(entry) if cutoff <= entry.0 => {
                    *entry = (cutoff, position.or(entry.1), item.clone())
                }
                Some(_) => {}
                None => self.0.push((cutoff, position, item.clone())),
            }
        }
        if turn.deadline().remaining().is_zero() {
            return Err(expired());
        }
        Ok(())
    }

    pub(super) fn publish(
        &mut self,
        on_event: &mut Option<&mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send)>,
    ) -> Result<(), ModelError> {
        for (_, position, item) in self.0.drain(..) {
            super::emit_output_item_replay(item, position, on_event)?;
        }
        Ok(())
    }
}
