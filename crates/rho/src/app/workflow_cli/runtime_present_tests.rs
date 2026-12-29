use pretty_assertions::assert_eq;
use serde_json::json;

use super::super::WORKFLOW_WIRE_VERSION;
use super::runtime_event_json;
use crate::{
    app::workflow_runtime::RuntimeEvent,
    workflow::{AttemptNumber, NodeId, NodeTerminalState, RunId, WorkflowOutcome},
};

// Covers: RuntimeEvent wire body comes from Serialize, with envelope fields layered on.
// Owner: workflow CLI runtime event presentation.
#[test]
fn runtime_event_json_matches_wire_shape() {
    let run_id = "00000000-0000-4000-8000-000000000001"
        .parse::<RunId>()
        .unwrap();
    let node = crate::workflow::TaskInstanceId::root(NodeId::new("build").unwrap());
    let attempt = AttemptNumber::new(2).unwrap();

    assert_eq!(
        runtime_event_json(
            1,
            run_id,
            &RuntimeEvent::StateChanged {
                revision: 7,
                activity: crate::app::workflow_runtime::WorkflowActivitySnapshot {
                    lifecycle: crate::workflow::RunLifecycle::Running,
                    outcome: None,
                    tasks: Default::default(),
                },
            }
        ),
        json!({
            "type": "state_changed",
            "revision": 7,
            "version": WORKFLOW_WIRE_VERSION,
            "sequence": 1,
            "run_id": run_id.to_string(),
        })
    );
    assert_eq!(
        runtime_event_json(
            2,
            run_id,
            &RuntimeEvent::NodeStarted {
                node: node.clone(),
                attempt
            }
        ),
        json!({
            "type": "node_started",
            "node": "s0.build",
            "attempt": 2,
            "version": WORKFLOW_WIRE_VERSION,
            "sequence": 2,
            "run_id": run_id.to_string(),
        })
    );
    assert_eq!(
        runtime_event_json(
            3,
            run_id,
            &RuntimeEvent::NodeFinished {
                node: node.clone(),
                outcome: NodeTerminalState::Success
            }
        ),
        json!({
            "type": "node_finished",
            "node": "s0.build",
            "outcome": "success",
            "version": WORKFLOW_WIRE_VERSION,
            "sequence": 3,
            "run_id": run_id.to_string(),
        })
    );
    assert_eq!(
        runtime_event_json(
            4,
            run_id,
            &RuntimeEvent::NeedsRecovery {
                nodes: vec![node.clone()]
            }
        ),
        json!({
            "type": "needs_recovery",
            "nodes": ["s0.build"],
            "version": WORKFLOW_WIRE_VERSION,
            "sequence": 4,
            "run_id": run_id.to_string(),
        })
    );
    assert_eq!(
        runtime_event_json(
            5,
            run_id,
            &RuntimeEvent::Completed {
                outcome: WorkflowOutcome::Failure
            }
        ),
        json!({
            "type": "completed",
            "outcome": "failure",
            "version": WORKFLOW_WIRE_VERSION,
            "sequence": 5,
            "run_id": run_id.to_string(),
        })
    );
    assert_eq!(
        runtime_event_json(
            6,
            run_id,
            &RuntimeEvent::NodeProgress {
                node: node.clone(),
                attempt,
                message: "tool: Bash".into(),
                detail: Some("git status".into()),
                completed: Some(2),
                total: None,
            }
        ),
        json!({
            "type": "node_progress",
            "node": "s0.build",
            "attempt": 2,
            "message": "tool: Bash",
            "detail": "git status",
            "completed": 2,
            "version": WORKFLOW_WIRE_VERSION,
            "sequence": 6,
            "run_id": run_id.to_string(),
        })
    );
}
