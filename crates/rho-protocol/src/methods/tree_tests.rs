use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::methods::{AgentRuntime, ContextHandoff, HandoffSide, ModelRef};

// Covers: a handoff's tree row keeps its counts flat in the row, as a
// compaction's row does, beside the handoff, so a client reads both rows'
// counts one way.
// Owner: protocol wire contract.
#[test]
fn a_compaction_row_with_a_handoff_round_trips_through_its_wire_form() {
    let model = |model: &str| {
        Some(ModelRef {
            provider: "anthropic".into(),
            model: model.into(),
        })
    };
    let row = TreeRowContent::Compaction {
        counts: CompactionCounts {
            previous_messages: 263,
            current_messages: 4,
            previous_tokens: 247_000,
            current_tokens: 9_000,
            cost_usd_micros: Some(60_000),
        },
        handoff: Some(ContextHandoff::new(
            HandoffSide::new(AgentRuntime::Rho, model("claude-opus-5-5")),
            HandoffSide::new(AgentRuntime::Rho, model("claude-sonnet-5-5")),
        )),
    };
    let wire = json!({
        "kind": "compaction",
        "previous_messages": 263,
        "current_messages": 4,
        "previous_tokens": 247_000,
        "current_tokens": 9_000,
        "cost_usd_micros": 60_000,
        "handoff": {
            "from": {"runtime": "rho", "model": {"provider": "anthropic", "model": "claude-opus-5-5"}},
            "to": {"runtime": "rho", "model": {"provider": "anthropic", "model": "claude-sonnet-5-5"}},
        },
    });
    assert_eq!(serde_json::to_value(&row).unwrap(), wire);
    assert_eq!(serde_json::from_value::<TreeRowContent>(wire).unwrap(), row);
}
