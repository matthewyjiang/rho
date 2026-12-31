use pretty_assertions::assert_eq;

use super::durable_artifacts_for_node;
use rho_workflow::{AttemptNumber, NodeTerminalState};

// Covers: the TUI must show the typed artifact metadata stored in the durable completion.
// Owner: workflow TUI snapshot projection.
#[test]
fn tui_artifacts_come_from_durable_completions() {
    let workflow =
        rho_workflow::test_support::workflow(vec![rho_workflow::test_support::agent_node(
            "inspect",
            &[],
            rho_workflow::WorkspaceAccess::ReadOnly,
        )]);
    let id = rho_workflow::test_support::id("inspect");
    let mut state = rho_workflow::test_support::state(&workflow);
    let artifact = rho_workflow::ArtifactRef {
        relative_path: "nodes/inspect/attempts/1/agent/answer.txt".into(),
        retained_bytes: 8,
        observed: rho_workflow::ArtifactObservation::Truncated {
            observed_bytes_at_least: 13,
        },
        digest: rho_workflow::Digest("sha256:test".into()),
    };
    state.root_scope_mut().completions.insert(
        id.clone(),
        rho_workflow::NodeCompletion {
            attempt: Some(AttemptNumber::new(1).unwrap()),
            outcome: NodeTerminalState::Success,
            cancellation_resume: None,
            command_exit: None,
            structured_output: None,
            artifacts: rho_workflow::AttemptArtifacts {
                answer: Some(artifact.clone()),
                ..rho_workflow::AttemptArtifacts::default()
            },
        },
    );

    assert_eq!(
        durable_artifacts_for_node(&state, &rho_workflow::TaskInstanceId::root(id)),
        vec![crate::tui::workflow::event_adapter::ArtifactReference {
            kind: rho_workflow::ArtifactKind::AgentAnswer,
            artifact,
        }]
    );
}
