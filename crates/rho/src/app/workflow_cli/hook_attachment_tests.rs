use super::*;
use crate::{
    app::workflow_runtime::test_support::{
        create_run_with_workflow, test_workflow, SuccessfulExecutor,
    },
    hooks::HookEngine,
    workflow::{WorkflowEvent, WorkflowStore},
};
use pretty_assertions::assert_eq;

// Covers: filtering unmatched hooks before commit, or recording without an engine.
// Owner: workflow CLI hook attachment.
#[tokio::test]
async fn only_an_absent_engine_suppresses_observation_markers() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let unmatched = Arc::new(HookEngine::new(
        Default::default(),
        Default::default(),
        Default::default(),
    ));
    for (engine, expected) in [(None, 0), (Some(unmatched), 4)] {
        let run = create_run_with_workflow(home.path(), workspace.path(), test_workflow());
        let runner = WorkflowRunner::new(
            home.path().to_owned(),
            workspace.path().to_owned(),
            RuntimeSecurity {
                project_trusted: false,
                project_plugins_trusted: false,
            },
            Arc::new(SuccessfulExecutor),
            Arc::new(SuccessfulExecutor),
        );
        let id = run.manifest.run_id;
        attach_workflow_hooks(runner, engine)
            .drive(id, RecoveryDecision::NormalResume, None)
            .await
            .unwrap();
        let events = WorkflowStore::new(home.path())
            .unwrap()
            .read_events(id)
            .unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|r| matches!(r.event, WorkflowEvent::HookObserved { .. }))
                .count(),
            expected
        );
    }
}
