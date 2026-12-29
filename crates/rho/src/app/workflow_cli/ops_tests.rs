use pretty_assertions::assert_eq;

use super::{RecoveryDecision, WorkflowOps};
use crate::workflow::{
    program_digest,
    test_support::{agent_node, workflow},
    workspace_identity, AgentRuntime, ResolvedNode, RunLifecycle, WorkflowStore, WorkspaceAccess,
};

// Covers: recovery approval must not mask a foreign workspace, tampering or a
// retired runtime. The tool recognizes the uncertain-attempts error by its text.
// Owner: shared CLI and tool workflow operations.
#[test]
fn saved_checks_precede_live_refusal_and_recovery_approval() {
    let home = tempfile::tempdir().unwrap();
    let config = crate::app::config_repository::ConfigRepository::temporary_for_tests().unwrap();
    config
        .update(|config| config.permission_mode = crate::permission::PermissionMode::Auto)
        .unwrap();
    let environment = crate::session_environment::SessionEnvironment::default();
    let ops = WorkflowOps {
        service: super::WorkflowService::new(WorkflowStore::new(home.path()).unwrap()),
        workspace: home.path().canonicalize().unwrap(),
        config_path: Some(config.configured_path().unwrap()),
        search_path: environment.current().path(),
        project_trust: environment.project_trust(),
        credentials: environment.credentials(),
    };
    let workspace = workspace_identity(&ops.workspace).unwrap();
    let graph = workflow(vec![agent_node("review", &[], WorkspaceAccess::ReadOnly)]);
    let mut plan = ops
        .service
        .store()
        .create_plan(
            &graph,
            workspace.clone(),
            &std::collections::BTreeMap::from([(
                "//workflow.star".to_owned(),
                "WORKFLOW = None".to_owned(),
            )]),
        )
        .unwrap();
    let mut run = ops.create_confirmed_run(&plan).unwrap();
    let resume = |run: &crate::workflow::StoredRun| {
        ops.prepare_resume(run, /*recover_uncertain*/ false)
    };
    assert_eq!(resume(&run).unwrap(), RecoveryDecision::NormalResume);
    run.state.state.lifecycle = RunLifecycle::NeedsRecovery;
    assert_eq!(
        resume(&run).unwrap_err().to_string(),
        format!(
            "workflow run {} has uncertain attempts; confirm that no prior process remains, then use --recover-uncertain",
            run.manifest.run_id
        )
    );
    assert_eq!(
        ops.prepare_resume(&run, /*recover_uncertain*/ true)
            .unwrap(),
        RecoveryDecision::ConfirmNoProcess
    );

    for resolved in plan.graph.resolved_nodes.values_mut() {
        if let ResolvedNode::Agent(agent) = resolved {
            agent.runtime = AgentRuntime::RetiredCursor;
            agent.executable = Some("/gone/cursor-agent".to_owned());
            agent.executable_identity = None;
        }
    }
    plan.manifest.workspace_identity = "elsewhere".to_owned();
    assert_eq!(
        ops.recheck_plan(&plan).unwrap_err().to_string(),
        format!(
            "workflow plan workspace is 'elsewhere', but the current workspace is '{workspace}'"
        )
    );
    plan.manifest.workspace_identity = workspace.clone();
    let retired = "frozen agent 'reviewer' was planned for the retired cursor runtime; plan the workflow again";
    assert_eq!(ops.recheck_plan(&plan).unwrap_err().to_string(), retired);

    run.graph = plan.graph;
    run.manifest.workspace_identity = "elsewhere".to_owned();
    run.manifest.consent.confirmed = false;
    assert_eq!(
        resume(&run).unwrap_err().to_string(),
        format!(
            "workflow run workspace is 'elsewhere', but the current workspace is '{workspace}'"
        )
    );
    run.manifest.workspace_identity = workspace;
    assert_eq!(
        resume(&run).unwrap_err().to_string(),
        "workflow run digest does not match its copied frozen graph"
    );
    run.manifest.program_digest = program_digest(&run.graph).unwrap();
    run.manifest.consent.confirmed = true;
    let invalid_consent = "workflow run consent does not match its copied frozen graph";
    assert_eq!(resume(&run).unwrap_err().to_string(), invalid_consent);
    run.manifest.consent.program_digest = run.manifest.program_digest.clone();
    run.manifest.consent.confirmed = false;
    assert_eq!(resume(&run).unwrap_err().to_string(), invalid_consent);
    run.manifest.consent.confirmed = true;
    assert_eq!(resume(&run).unwrap_err().to_string(), retired);
}
