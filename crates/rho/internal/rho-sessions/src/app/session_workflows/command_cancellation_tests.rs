use super::{CommandHostFactory, WorkflowCommandExecutor};
use pretty_assertions::assert_eq;
use rho_providers::provider;
use rho_workflow::driver::test_support::*;
use rho_workflow::driver::*;
use rho_workflow::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

const CUSTOM: &str = "workflow-command-attempt-host";

struct AllowCommandHosts {
    scoped_attempts: AtomicUsize,
}
impl CommandHostFactory for AllowCommandHosts {
    fn create(
        &self,
        tool: crate::tools::process::WorkflowCommandTool,
        labels: rho_sdk::hooks::HookHostLabels,
    ) -> Result<rho_sdk::ToolHost, RuntimeError> {
        if provider::provider_descriptor(CUSTOM).is_some() {
            self.scoped_attempts.fetch_add(1, Ordering::Relaxed);
        }
        rho_sdk::ToolHost::builder()
            .tool(tool)
            .workspace_policy(crate::app::policy::AppPolicy::Allow)
            .hook_host_labels(labels)
            .build()
            .map_err(|error| RuntimeError::Executor(error.to_string()))
    }
}

// Frozen handle-based command launch is Linux/Android-only.
fn command_workflow(
    workspace: &std::path::Path,
    ready: &std::path::Path,
    marker: &std::path::Path,
) -> FrozenWorkflow {
    let mut workflow = test_workflow();
    let executable = std::path::Path::new("/bin/sh").canonicalize().unwrap();
    let cwd = workspace.canonicalize().unwrap();
    let quote = |path: &std::path::Path| shell_words::quote(&path.to_string_lossy()).into_owned();
    // Park on sleep until cancellation; regular-file readiness avoids blocking FIFO opens.
    let script = format!("if test -f {marker}; then printf resumed; printf done >&2; exit 0; fi; : > {marker}; printf first; printf err >&2; : > {ready}; exec sleep 1000", marker = quote(marker), ready = quote(ready));
    let node = workflow
        .program
        .root
        .nodes
        .get_mut(&node_id("inspect"))
        .unwrap();
    node.execution = NodeExecution::Command(CommandNode::Shell {
        executable: executable.to_string_lossy().into_owned(),
        arguments: vec!["-c".into()],
        command: script,
        cwd: ".".into(),
        output: None,
    });
    node.max_output_bytes = 4;
    workflow.resolved_nodes.insert(
        node_id("inspect"),
        ResolvedNode::Command(Box::new(ResolvedCommand {
            executable: executable.to_string_lossy().into_owned(),
            executable_identity: freeze_executable_identity(&executable, |_| None).unwrap(),
            exact_path: true,
            cwd: cwd.to_string_lossy().into_owned(),
            cwd_identity: freeze_directory_identity(&cwd).unwrap(),
            environment_policy: "empty".into(),
        })),
    );
    workflow.program_digest = rho_workflow::test_support::program_digest(&workflow).unwrap();
    workflow
}

// Covers: real process cancellation retains both streams and typed result across resume.
// Owner: durable workflow command runtime. Frozen handle launch is Linux/Android-only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_command_cancellation_loads_and_resumes_with_complete_result() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let ready = workspace.path().join("ready");
    let marker = workspace.path().join("first-attempt");
    let run = create_run_with_workflow(
        home.path(),
        workspace.path(),
        command_workflow(workspace.path(), &ready, &marker),
    );
    // Tokio does not inherit the run's task-local providers when spawning a node.
    let names = {
        let _lock = provider::custom_provider_registry_test_lock();
        provider::intern_custom_openai_compatible_providers([CUSTOM]).unwrap()
    };
    assert!(provider::provider_descriptor(CUSTOM).is_none());
    let hosts = Arc::new(AllowCommandHosts {
        scoped_attempts: AtomicUsize::new(0),
    });
    let command_executor: Arc<dyn WorkflowNodeExecutor<CommandInvocation>> =
        Arc::new(WorkflowCommandExecutor::new(
            rho_sdk::ProcessEnvironment::Empty.into(),
            hosts.clone(),
            names,
        ));
    let active_runner = Arc::new(WorkflowRunner::new(
        home.path().to_owned(),
        workspace.path().to_owned(),
        RuntimeSecurity {
            project_trusted: true,
            project_plugins_trusted: true,
        },
        Arc::new(SuccessfulExecutor),
        Arc::clone(&command_executor),
    ));
    let worker_runner = Arc::clone(&active_runner);
    let run_id = run.manifest.run_id;
    let worker = tokio::spawn(async move {
        worker_runner
            .drive(run_id, RecoveryDecision::NormalResume, None)
            .await
    });
    // Early exit must not leave a detached drive holding run/checkout locks.
    struct AbortOnDrop(Option<tokio::task::JoinHandle<Result<StoredRun, RuntimeError>>>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            if let Some(handle) = self.0.take() {
                handle.abort();
            }
        }
    }
    let mut worker = AbortOnDrop(Some(worker));
    within_budget("command ready signal", async {
        loop {
            if tokio::fs::try_exists(&ready).await.unwrap_or(false) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    active_runner
        .cancellation_request(run_id)
        .request()
        .unwrap();
    let cancelled = join_within_budget(
        "real command cancellation",
        worker.0.take().expect("worker handle"),
    )
    .await
    .unwrap();
    assert_eq!(hosts.scoped_attempts.load(Ordering::Relaxed), 1);
    let loaded = WorkflowStore::new(home.path())
        .unwrap()
        .load_run(run_id)
        .unwrap();
    assert_eq!(loaded.state, cancelled.state);
    let completion = completion(&loaded, "inspect");
    assert_eq!(completion.command_exit, Some(CommandExit::Cancellation));
    assert_eq!(completion.outcome, NodeTerminalState::Cancellation);
    let stdout = completion.artifacts.stdout.as_ref().unwrap();
    let stderr = completion.artifacts.stderr.as_ref().unwrap();
    assert!(stdout.retained_bytes <= 4);
    assert!(stderr.retained_bytes <= 4);
    let directory = WorkflowLayout::new(home.path()).run(run_id);
    let command_outcome: CommandOutcome = serde_json::from_slice(
        &std::fs::read(
            directory.join(
                &completion
                    .artifacts
                    .command_outcome
                    .as_ref()
                    .unwrap()
                    .relative_path,
            ),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(command_outcome.exit, CommandExit::Cancellation);
    assert_eq!(command_outcome.stdout, *stdout);
    assert_eq!(command_outcome.stderr, *stderr);
    let resumed_runner = WorkflowRunner::new(
        home.path().to_owned(),
        workspace.path().to_owned(),
        RuntimeSecurity {
            project_trusted: true,
            project_plugins_trusted: true,
        },
        Arc::new(SuccessfulExecutor),
        command_executor,
    );
    let resumed = within_budget(
        "command resume",
        resumed_runner.drive(run_id, RecoveryDecision::NormalResume, None),
    )
    .await
    .unwrap();
    assert_eq!(hosts.scoped_attempts.load(Ordering::Relaxed), 2);
    assert!(provider::provider_descriptor(CUSTOM).is_none());
    assert_eq!(
        resumed.state.state.outcome(),
        Some(WorkflowOutcome::Success)
    );
    assert_eq!(
        resumed.state.state.root_scope().command_exits[&node_id("inspect")],
        CommandExit::Code { code: 0 }
    );
}

// Covers: reading the previous cancellation must not consume the resumed run's success.
// Owner: session workflow tool and parent completion delivery.
#[tokio::test]
async fn status_after_resume_preserves_the_new_completion() {
    use crate::app::session_workflows::tool_service::workflow_tool_service;
    use crate::tools::workflow::{WorkflowToolRequest, WorkflowToolResult};
    use crate::tools::workflow_tracker::WorkflowRunTracker;
    use rho_sdk::tool::{tool_progress_channel, ToolContext};

    // Store, hooks and configuration resolve the process home.
    let thread = std::thread::current();
    let name = thread.name().unwrap();
    const CHILD: &str = "RHO_WORKFLOW_RESUME_TEST";
    if std::env::var(CHILD).as_deref() != Ok(name) {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env_clear()
            .env(CHILD, name)
            .env("HOME", home.path())
            .env("RHO_HOME", home.path())
            .env("TMPDIR", home.path())
            .current_dir(home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let home = rho_other_agents::paths::rho_dir().unwrap();
    let config = home.join("config.toml");
    std::fs::write(&config, "[behavior]\npermission_mode = \"bypass\"\n").unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let cwd = workspace.path();
    let marker = cwd.join("first-attempt");
    std::fs::write(&marker, "").unwrap();
    let workflow = command_workflow(cwd, &cwd.join("ready"), &marker);
    let runner = WorkflowRunner::new(
        home.clone(),
        cwd.to_owned(),
        RuntimeSecurity {
            project_trusted: true,
            project_plugins_trusted: true,
        },
        Arc::new(SuccessfulExecutor),
        Arc::new(SuccessfulExecutor),
    );
    let (progress, _receiver) = tool_progress_channel(std::num::NonZeroUsize::MIN);
    let context = ToolContext::new(
        /*workspace*/ None,
        rho_sdk::CancellationToken::new(),
        progress,
    );
    let run = create_run_with_workflow(&home, cwd, workflow);
    let run_id = run.manifest.run_id;
    runner.cancellation_request(run_id).request().unwrap();
    let cancelled = within_budget(
        "initial cancellation",
        runner.drive(run_id, RecoveryDecision::NormalResume, None),
    )
    .await
    .unwrap();
    assert_eq!(
        cancelled.state.state.outcome(),
        Some(WorkflowOutcome::Cancellation)
    );

    let tracker = WorkflowRunTracker::new();
    tracker.bind_parent_session("parent");
    let service = workflow_tool_service(
        crate::tools::sdk_registry::test_host(),
        cwd.to_owned(),
        Some(config),
        tracker.clone(),
        crate::app::subagent_pool::SubagentPool::Own,
        Default::default(),
    );
    let resume = WorkflowToolRequest::Resume {
        run_id,
        recover_uncertain: false,
    };
    let status = async || {
        let request = WorkflowToolRequest::Status { run_id };
        service.prepare(&request).unwrap();
        let WorkflowToolResult::Run {
            result: Some(result),
            ..
        } = service.execute(request, &context).await.unwrap()
        else {
            panic!("expected a terminal workflow status");
        };
        result.outcome
    };
    service.prepare(&resume).unwrap();
    service.execute(resume.clone(), &context).await.unwrap();
    // Current-thread Tokio keeps the spawned drive queued until this task yields.
    let previous = status().await;
    let live = tracker.has_live("parent");
    let visible = tracker.rail_summaries("parent").len();
    within_budget("resumed drive", tracker.notified_owned()).await;
    assert_eq!(previous, WorkflowOutcome::Cancellation);
    assert!(live);
    assert_eq!(visible, 1);
    // A read that started before the drive ran can also arrive after it ends.
    tracker.observe_terminal(&cancelled);
    let notices = tracker.take_notifications("parent");
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].finished.outcome, Some(WorkflowOutcome::Success));

    tracker.restore_notifications(&notices);
    assert_eq!(status().await, WorkflowOutcome::Success);
    assert!(tracker.take_notifications("parent").is_empty());

    // A completed success resumes without writing a new revision. Reading
    // that result before the driver exits already counts as delivery.
    service.execute(resume, &context).await.unwrap();
    let current = status().await;
    within_budget("completed resume", tracker.notified_owned()).await;
    assert_eq!(current, WorkflowOutcome::Success);
    assert!(tracker.take_notifications("parent").is_empty());
}
