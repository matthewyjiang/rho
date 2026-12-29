use pretty_assertions::assert_eq;

// Covers: a plan frozen for the removed cursor runtime says it must be planned
// again before recheck looks at its frozen executable, which may be gone.
// Owner: workflow plan recheck.
#[test]
fn recheck_refuses_a_retired_runtime_before_its_executable() {
    use crate::workflow::{
        test_support::{agent_node, workflow},
        AgentRuntime, ResolvedNode, WorkspaceAccess,
    };

    let mut graph = workflow(vec![agent_node("review", &[], WorkspaceAccess::ReadOnly)]);
    for resolved in graph.resolved_nodes.values_mut() {
        if let ResolvedNode::Agent(agent) = resolved {
            agent.runtime = AgentRuntime::RetiredCursor;
            agent.executable = Some("/gone/cursor-agent".to_owned());
            agent.executable_identity = None;
        }
    }

    let error = super::recheck_frozen_graph(
        &graph,
        /*config_path*/ None,
        /*search_path*/ None,
        crate::workspace::ProjectTrusts::UNTRUSTED,
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "frozen agent 'reviewer' was planned for the retired cursor runtime; plan the workflow again"
    );
}
