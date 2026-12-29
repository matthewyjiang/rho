use super::*;
use crate::{
    app::workflow_runtime::{
        test_support::*, AgentInvocation, WorkflowExecutionFuture, WorkflowNodeExecutor,
    },
    workflow::WorkflowLayout,
};
use pretty_assertions::assert_eq;
use std::{sync::Mutex, time::Duration};

struct Finish(NodeTerminalState);

impl WorkflowNodeExecutor<AgentInvocation> for Finish {
    fn execute<'a>(
        &'a self,
        _: NodeExecutionRequest<AgentInvocation>,
    ) -> WorkflowExecutionFuture<'a> {
        Box::pin(async move { Ok(NodeExecutionResult::terminal(self.0)) })
    }
}

// Covers: observers seeing the previous snapshot or journal entry at notification time.
// Owner: workflow drive session.
#[tokio::test]
async fn observation_sees_its_durable_marker_and_snapshot() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    for (outcome, terminal) in [
        (NodeTerminalState::Success, "workflow_completed"),
        (NodeTerminalState::Cancellation, "workflow_cancelled"),
        (NodeTerminalState::Failure, "workflow_failed"),
    ] {
        let run = create_run(home.path(), workspace.path());
        let store = WorkflowStore::new(home.path()).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let calls = seen.clone();
        let mut driver = runner(home.path(), workspace.path(), Arc::new(SuccessfulExecutor));
        set_agent_executor(&mut driver, Finish(outcome));
        let driver = driver.with_observer(move |id, _, observation| {
            let (snapshot, events) = store.load_run_with_events(id).unwrap();
            let last = events.last().unwrap();
            assert_eq!(snapshot.state.last_event_sequence, last.sequence);
            let WorkflowEvent::HookObserved {
                event,
                node,
                attempt,
            } = &last.event
            else {
                panic!("missing observation marker")
            };
            let (expected, task, number) = match observation {
                WorkflowObservation::Started => ("workflow_started", None, None),
                WorkflowObservation::NodeStarted { node, attempt } => {
                    ("workflow_node_started", Some(node), Some(attempt))
                }
                WorkflowObservation::NodeFinished { node, attempt, .. } => {
                    ("workflow_node_finished", Some(node), Some(attempt))
                }
                WorkflowObservation::Completed { .. } => ("workflow_completed", None, None),
                WorkflowObservation::Cancelled { .. } => ("workflow_cancelled", None, None),
                WorkflowObservation::Failed { .. } => ("workflow_failed", None, None),
            };
            assert_eq!(
                (event.as_str(), node.as_ref(), *attempt),
                (expected, task, number)
            );
            calls.lock().unwrap().push(expected);
        });
        driver
            .drive(run.manifest.run_id, RecoveryDecision::NormalResume, None)
            .await
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                "workflow_started",
                "workflow_node_started",
                "workflow_node_finished",
                terminal
            ]
        );
    }
}

// Covers: an appended marker alone must not trigger a call if its snapshot fails.
// Owner: workflow drive session.
#[tokio::test]
async fn failed_snapshot_prevents_observation() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let id = create_run(home.path(), workspace.path()).manifest.run_id;
    let run = runner(home.path(), workspace.path(), Arc::new(SuccessfulExecutor))
        .drive(id, RecoveryDecision::NormalResume, None)
        .await
        .unwrap();
    let store = WorkflowStore::new(home.path()).unwrap();
    let mut guard = store.lock_run(id).unwrap();
    store.save_state(&mut guard, &run.state).unwrap();
    let mut journal = RunJournal {
        store,
        guard,
        directory: run_directory(home.path(), id),
        run,
    };
    let state = WorkflowLayout::new(home.path()).run_state(id);
    std::fs::remove_file(&state).unwrap();
    std::fs::create_dir(state).unwrap();
    assert!(observe_workflow_completion(
        Some(&|_, _, _| panic!("observed without a snapshot")),
        &mut journal,
        Duration::ZERO
    )
    .is_err());
    let events = journal.store.read_events(id).unwrap();
    assert!(
        matches!(&events.last().unwrap().event, WorkflowEvent::HookObserved { event, .. } if event == "workflow_completed")
    );
}
