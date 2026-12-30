use pretty_assertions::assert_eq;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use super::{WorkflowApprovalMode, WorkflowRuntime};
use crate::app::subagent_pool::SubagentPool;
use rho_workflow::driver::artifacts;
use rho_workflow::driver::test_support;
use rho_workflow::driver::AgentInvocation;
use rho_workflow::driver::NodeExecutionRequest;
use rho_workflow::driver::NodeExecutionResult;
use rho_workflow::driver::RecoveryDecision;
use rho_workflow::driver::WorkflowExecutionFuture;
use rho_workflow::driver::WorkflowNodeExecutor;
use rho_workflow::NodeTerminalState;

struct Agent(NodeTerminalState);

impl WorkflowNodeExecutor<AgentInvocation> for Agent {
    fn execute<'a>(
        &'a self,
        request: NodeExecutionRequest<AgentInvocation>,
    ) -> WorkflowExecutionFuture<'a> {
        Box::pin(async move {
            let mut result = NodeExecutionResult::terminal(self.0);
            let directory = request.attempt_directory.join("agent");
            fs::create_dir_all(&directory)?;
            result.artifacts.answer = Some(artifacts::write_artifact(
                &request.run_directory,
                &directory.join("answer.txt"),
                b"answer",
            )?);
            Ok(result)
        })
    }
}

// Covers: a run drops, reorders or changes the envelopes seen by workflow hooks.
// Owner: workflow CLI runtime wiring.
#[tokio::test]
async fn workflow_hook_envelopes_in_queue_order() {
    // Hook discovery and the run store both use the process's RHO_HOME.
    let thread = std::thread::current();
    let name = thread.name().unwrap();
    const CHILD: &str = "RHO_WORKFLOW_HOOK_TEST";
    if std::env::var(CHILD).as_deref() != Ok(name) {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, name)
            .env("RHO_HOME", home.path())
            .env_remove(crate::hooks::IN_HOOK_ENV)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(home.path().join("hooks.toml").is_file());
        return;
    }
    let home = rho_other_agents::paths::rho_dir().unwrap();
    let mut config = String::from("version = 1\n");
    for event in [
        "workflow_started",
        "workflow_node_started",
        "workflow_node_finished",
        "workflow_completed",
        "workflow_cancelled",
        "workflow_failed",
    ] {
        config.push_str(&format!(
            "[[hook]]\nid = \"{event}\"\non = \"{event}\"\ncommand = [\"unused\"]\ntimeout = \"5s\"\n"
        ));
    }
    use std::io::Write;
    fs::File::create_new(home.join("hooks.toml"))
        .unwrap()
        .write_all(config.as_bytes())
        .unwrap();
    let settings = crate::app::config_repository::ConfigRepository::temporary_for_tests().unwrap();
    settings
        .update(|config| {
            config.permission_mode = rho_other_agents::permission::PermissionMode::Supervised
        })
        .unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let mut ids = HashSet::new();
    for (outcome, wire, terminal) in [
        (NodeTerminalState::Success, "success", "workflow_completed"),
        (
            NodeTerminalState::Cancellation,
            "cancellation",
            "workflow_cancelled",
        ),
        (NodeTerminalState::Failure, "failure", "workflow_failed"),
    ] {
        let run = test_support::create_run_with_workflow(
            &home,
            workspace.path(),
            test_support::test_workflow(),
        );
        let mut runtime = WorkflowRuntime::build(
            crate::tools::sdk_registry::test_host(),
            &run,
            workspace.path(),
            Some(settings.configured_path().unwrap()),
            WorkflowApprovalMode::non_interactive(Default::default()),
            SubagentPool::Own,
            Default::default(),
        )
        .unwrap();
        let capture = runtime
            .hosts
            .hooks
            .as_ref()
            .unwrap()
            .engine()
            .capture_queue();
        let runner = Arc::get_mut(&mut runtime.runner).unwrap();
        test_support::set_agent_executor(runner, Agent(outcome));
        let now_ms = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis()
        };
        let before = now_ms();
        let start = Instant::now();
        runner
            .drive(run.manifest.run_id, RecoveryDecision::NormalResume, None)
            .await
            .unwrap();
        let elapsed = start.elapsed().as_millis();
        let window = before..=now_ms();
        let mut events = capture();
        runtime.shutdown().await;
        assert_eq!(events.len(), 4);
        let run_id = run.manifest.run_id.to_string();
        assert!(ids.insert(uuid_v4(&run_id)));
        for event in &mut events {
            assert!(ids.insert(uuid_v4(event["event_id"].as_str().unwrap())));
            assert!(window.contains(&u128::from(event["timestamp_unix_ms"].as_u64().unwrap())));
            assert_eq!(event["payload"]["workflow_run_id"], run_id);
            event["event_id"] = json!("<event>");
            event["timestamp_unix_ms"] = json!("<timestamp>");
            event["payload"]["workflow_run_id"] = json!("<run>");
        }
        let node_ms = events[2]["payload"]["duration_ms"].as_u64().unwrap();
        let run_ms = events[3]["payload"]["duration_ms"].as_u64().unwrap();
        // timing-ok: The node runs inside the workflow, so their durations must nest regardless of speed.
        assert!(node_ms <= run_ms && u128::from(run_ms) <= elapsed);
        events[2]["payload"]["duration_ms"] = json!("<node_ms>");
        events[3]["payload"]["duration_ms"] = json!("<run_ms>");
        assert_eq!(events, expected(wire, terminal));
    }
}

fn uuid_v4(value: &str) -> uuid::Uuid {
    let id = uuid::Uuid::parse_str(value).unwrap();
    assert_eq!(id.to_string(), value);
    assert_eq!(id.get_version_num(), 4);
    assert_eq!(id.get_variant(), uuid::Variant::RFC4122);
    id
}

fn expected(outcome: &str, terminal: &str) -> Vec<Value> {
    let digest = "sha256:5b3c8319d7b64ac0d08b33569a5b524c506acd1a89fb8cc2636a2f2ab4964400";
    let envelope = |event: &str, payload: Value| {
        json!({
            "schema_version": 3, "event": event, "event_id": "<event>",
            "timestamp_unix_ms": "<timestamp>",
            "identity": {"session_id": null, "parent_session_id": null, "run_id": null},
            "workspace": {"root": null}, "bounds": {"truncated": false, "fields": []},
            "payload": payload
        })
    };
    vec![
        envelope(
            "workflow_started",
            json!({"workflow_run_id": "<run>", "plan_digest": digest}),
        ),
        envelope(
            "workflow_node_started",
            json!({
                "workflow_run_id": "<run>", "plan_digest": digest, "node_id": "s0.inspect", "attempt": 1
            }),
        ),
        envelope(
            "workflow_node_finished",
            json!({
                "workflow_run_id": "<run>", "plan_digest": digest, "node_id": "s0.inspect", "attempt": 1,
                "outcome": outcome, "duration_ms": "<node_ms>", "artifact_references": [{
                    "kind": "agent_answer", "relative_path": "nodes/s0.inspect/attempts/1/agent/answer.txt",
                    "retained_bytes": 6, "observed": {"kind": "complete", "observed_bytes": 6},
                    "digest": "sha256:0db52f4076c082518412afd3dd3576e2cb0c63703fd7fed5e23ade60efef31d9"
                }]
            }),
        ),
        envelope(
            terminal,
            json!({
                "workflow_run_id": "<run>", "plan_digest": digest, "outcome": outcome, "duration_ms": "<run_ms>"
            }),
        ),
    ]
}
