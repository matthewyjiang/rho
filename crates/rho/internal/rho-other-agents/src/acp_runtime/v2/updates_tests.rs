use super::*;
use pretty_assertions::assert_eq;

// Covers: how a v2 turn's stop reason classifies the run. A reason v1 also
// has keeps its v1 meaning and label; an `error` stop fails with the agent's
// message; an absent reason is an ordinary end; and a local cancel stays
// Stopped whatever the agent reports.
// Owner: protocol stop-reason classification.
#[test]
fn v2_stop_reasons_classify_the_turn() {
    let failed = || {
        let mut error = v2::Error::internal_error();
        error.message = "model overloaded".into();
        v2::StopReason::Error(v2::ErrorStopReason::new().error(error))
    };
    let cases = [
        (
            None,
            false,
            (TurnClassification::Success, Some(v1::StopReason::EndTurn)),
        ),
        (
            Some(v2::StopReason::MaxTokens),
            false,
            (
                TurnClassification::Failure {
                    subtype: "max_tokens",
                },
                Some(v1::StopReason::MaxTokens),
            ),
        ),
        (
            Some(failed()),
            false,
            (
                TurnClassification::AgentFailed {
                    message: Some("model overloaded".to_owned()),
                    wants_sign_in: false,
                },
                None,
            ),
        ),
        (Some(failed()), true, (TurnClassification::Stopped, None)),
        (
            Some(v2::StopReason::EndTurn),
            true,
            (TurnClassification::Stopped, Some(v1::StopReason::EndTurn)),
        ),
    ];
    for (stop, cancelled_by_us, expected) in cases {
        let end = TurnEnd::of(stop.as_ref(), cancelled_by_us);
        assert_eq!((end.classification, end.reason), expected, "{stop:?}");
    }
}

// Covers: a v2 checklist plan renders as v1's `plan`, which the attach view
// draws, its removal clears it, and a markdown plan, which v1 cannot draw,
// is not rendered. Wire shapes as claude-agent-acp 0.114.0 sends them.
// Owner: v2 update rendering.
#[test]
fn v2_plans_render_as_v1_plans() {
    let entry = serde_json::json!({"content": "Write a.txt", "priority": "medium", "status": "in_progress"});
    let cases = [
        (
            serde_json::json!({"sessionUpdate": "plan_update", "plan": {"type": "items", "planId": "plan", "entries": [entry]}}),
            Some(serde_json::json!({"sessionUpdate": "plan", "entries": [entry]})),
        ),
        (
            serde_json::json!({"sessionUpdate": "plan_removed", "planId": "plan"}),
            Some(serde_json::json!({"sessionUpdate": "plan", "entries": []})),
        ),
        (
            serde_json::json!({"sessionUpdate": "plan_update", "plan": {"type": "markdown", "planId": "plan", "content": "# Steps"}}),
            None,
        ),
    ];
    for (wire, expected) in cases {
        let update: v2::SessionUpdate = serde_json::from_value(wire.clone()).unwrap();
        let rendered = rendered(&update, &mut ToolCalls::default())
            .map(|update| serde_json::to_value(update.unwrap()).unwrap());
        assert_eq!(rendered, expected, "{wire}");
    }
}
