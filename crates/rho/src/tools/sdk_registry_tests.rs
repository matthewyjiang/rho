#[cfg(unix)]
use std::sync::Mutex;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelResponse, ToolCall},
    provider::{ScriptedProvider, ScriptedTurn},
    tool::{ToolErrorKind, ToolOrigin},
    CapabilityKind, Rho, RunEvent, ScopedWorkspacePolicy, SessionOptions, ToolCompletion,
    UserInput, Workspace,
};
#[cfg(unix)]
use rho_sdk::{
    ApprovalAuditDecision, ApprovalDecision, ApprovalFuture, ApprovalHandler, ApprovalRequest,
    CapabilityOperation, CapabilitySource, ProcessEnvironment,
};
use serde_json::json;

use super::*;

fn capabilities(names: &[&str]) -> AgentCapabilities {
    AgentCapabilities::new(
        names
            .iter()
            .map(|name| ToolCapability::parse((*name).to_string()))
            .collect(),
    )
}

// Covers: switching delegation replaces each native entry point the session
// has, in place, and adds none it lacks, so a session that may launch but
// not manage children (or neither) gains no tool. Owner: app inventory.
#[test]
fn delegation_replacement_swaps_only_the_entry_points_present() {
    fn named_tool(name: &str) -> Arc<dyn Tool> {
        Arc::new(rho_sdk::tool::ScriptedTool::new(
            rho_sdk::model::ToolSpec {
                name: name.into(),
                description: String::new(),
                input_schema: json!({"type": "object"}),
            },
            rho_sdk::tool::ScriptedToolOutcome::Success(rho_sdk::tool::ToolOutput::text("ok")),
        ))
    }

    for names in [
        vec!["read_file", "agent", "agents"],
        vec!["read_file", "agent"],
        vec!["read_file", "agents"],
        vec!["read_file"],
    ] {
        let original = names
            .iter()
            .map(|name| named_tool(name))
            .collect::<Vec<_>>();
        let mut tools = AppToolSet::disabled();
        tools.add_bundle(StaticToolBundle::new(original.clone()));
        let (agent, agents) = (named_tool("agent"), named_tool("agents"));
        tools.replace_delegation_tools(Arc::clone(&agent), Arc::clone(&agents));

        assert_eq!(tools.unfiltered_names().collect::<Vec<_>>(), names);
        for (name, before) in names.iter().zip(&original) {
            let expected = match *name {
                "agent" => &agent,
                "agents" => &agents,
                _ => before,
            };
            assert!(
                Arc::ptr_eq(&tools.tool_named(name).unwrap(), expected),
                "{names:?}: {name}"
            );
        }
    }
}

struct RegistryWorkflowService;

impl super::super::workflow::WorkflowToolService for RegistryWorkflowService {
    fn execute<'a>(
        &'a self,
        _request: super::super::workflow::WorkflowToolRequest,
        _context: &'a rho_sdk::tool::ToolContext,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        super::super::workflow::WorkflowToolResult,
                        rho_sdk::tool::ToolError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async {
            Ok(super::super::workflow::WorkflowToolResult::Validate {
                valid: true,
                diagnostics: Vec::new(),
            })
        })
    }
}

/// A tool set with every opt-in tool on, over the built-in agents, and the
/// config it was built from.
fn every_tool(root: &std::path::Path, edit_tool: crate::config::EditTool) -> (Config, AppToolSet) {
    let config = Config {
        edit_tool,
        // Every opt-in browser tool, so the registry holds them all.
        browser: crate::browser::config::BrowserConfig {
            javascript_exec: true,
            upload_dir: Some(root.to_owned()),
            ..Default::default()
        },
        ..Config::with_test_model()
    };
    let options = ToolSetOptions::default()
        .advisor(AdvisorSessionStore::new())
        .delegation(DelegationConfig::new(
            root.to_owned(),
            root.join("config.toml"),
            Some(Arc::new(
                crate::agent::AgentCatalog::from_sources(Default::default()).unwrap(),
            )),
            crate::app::subagent_pool::SubagentPool::Own,
        ))
        .workflow(Arc::new(RegistryWorkflowService))
        .triggers(Some(
            crate::app::triggers::test_support::triggers_in(root)
                .inbox(rho_protocol::SessionId::new("home")),
        ))
        // A daemon's browser, which starts nothing until a tool runs.
        .browser(crate::browser::Browsers::session(
            crate::browser::Browsers::for_daemon(
                root,
                Box::new(|| Box::pin(async { Default::default() })),
            )
            .as_ref(),
            &rho_sdk::SessionId::new(),
        ));
    let mut tools = AppToolSet::new(
        crate::tools::sessions::bundle,
        &config,
        RuntimeDiagnostics::new(&config),
        options,
    )
    .with_plan_exit_host(&config);
    tools.set_plan_exit_registered(rho_other_agents::permission::PermissionMode::Plan);
    // Advisor mode is off by default; the registry still owns the name.
    tools.set_advisor_registered(true);
    (config, tools)
}

// Covers: what rho's tools tell a model, their schemas, the agents they
// offer and the errors that list runtimes included, leaves out Kiro while it
// is a preview, so no agent starts it unasked; yet `kiro` is accepted, by
// the schema too, from one told to use it.
// Owner: application tool registry (the text for models).
#[test]
fn text_for_models_leaves_out_kiro_which_still_works() {
    use crate::session::command::Action;

    let root = tempfile::tempdir().unwrap();
    let (_, tools) = every_tool(root.path(), crate::config::EditTool::default());
    let mut told: Vec<String> = tools
        .tools()
        .iter()
        .map(|tool| {
            let spec = tool.spec();
            format!("{}: {} {}", spec.name, spec.description, spec.input_schema)
        })
        .collect();
    // What `rho mcp serve` tells other agents.
    told.extend(Action::ALL.into_iter().map(|action| {
        let schema = serde_json::Value::Object(action.input_schema());
        format!("{}: {} {schema}", action.name(), action.description())
    }));
    let new = |runtime: &str| {
        let call = json!({"workspace": "/w", "prompt": "go", "runtime": runtime});
        Action::New.check_arguments(call.as_object().unwrap())
    };
    told.push(new("nonsense").unwrap_err().to_string());
    told.push(
        "nonsense"
            .parse::<rho_other_agents::agent_runtime::AgentRuntime>()
            .unwrap_err()
            .to_string(),
    );
    let on_rho = rho_other_agents::runtime_options::RuntimeOptionError::OnRho {
        options: "platform".into(),
    };
    told.push(on_rho.to_string());

    let names = |runtime: &str| -> Vec<&String> {
        let names = told.iter();
        names
            .filter(|text| text.to_lowercase().contains(runtime))
            .collect()
    };
    assert_eq!(names("kiro"), Vec::<&String>::new());
    // The texts that name runtimes are among those read: the `sessions`
    // tool, the server's `new`, and the three errors.
    assert_eq!(names("antigravity").len(), 5);
    let runtime = &Action::New.input_schema()["properties"]["runtime"];
    assert!(!runtime.to_string().contains("enum"), "{runtime}");
    assert!(new("kiro").is_ok());
}

// Covers: hook matcher names must not drift from the application tool registry.
// Owner: application tool registry.
#[test]
fn canonical_tool_names_match_the_unfiltered_registry() {
    fn normalized(names: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut names = names
            .into_iter()
            .map(|name| match name.as_str() {
                "bash" | "powershell" => "shell".to_owned(),
                _ => name,
            })
            .collect::<Vec<_>>();
        names.sort_unstable();
        names.dedup();
        names
    }

    let root = tempfile::tempdir().unwrap();
    let mut model_names = Vec::new();
    for edit_tool in [
        crate::config::EditTool::Pinned(rho_tools::EditFormat::ApplyPatch),
        crate::config::EditTool::Pinned(rho_tools::EditFormat::StrReplace),
    ] {
        let (config, tools) = every_tool(root.path(), edit_tool);
        let names = tools.unfiltered_names().collect::<Vec<_>>();
        let selected = config.resolved_edit_tool().tool_name();
        for name in ["apply_patch", "str_replace"] {
            assert_eq!(
                names.iter().any(|candidate| candidate == name),
                name == selected,
                "edit_tool={edit_tool:?} name={name}"
            );
        }
        model_names.extend(names);
    }

    for name in super::super::HOST_ONLY_TOOL_NAMES
        .iter()
        .chain(super::super::DELEGATED_OPT_IN_TOOL_NAMES.iter())
    {
        assert!(!model_names.iter().any(|candidate| candidate == name));
    }
    let registry_names = model_names.into_iter().chain(
        super::super::HOST_ONLY_TOOL_NAMES
            .iter()
            .chain(super::super::DELEGATED_OPT_IN_TOOL_NAMES.iter())
            .map(|name| (*name).to_owned()),
    );

    assert_eq!(
        normalized(registry_names),
        normalized(
            super::super::canonical_tool_names()
                .iter()
                .map(|name| (*name).to_owned())
        )
    );
}

struct RecordingBundle {
    tools: Vec<Arc<dyn Tool>>,
    shutdown: Arc<AtomicBool>,
}

impl ToolBundle for RecordingBundle {
    fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.tools
    }

    fn shutdown(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move { self.shutdown.store(true, Ordering::SeqCst) })
    }
}

#[tokio::test]
async fn shuts_down_feature_bundles_through_the_generic_lifecycle() {
    let shutdown = Arc::new(AtomicBool::new(false));
    let mut tool_set = AppToolSet::disabled();
    tool_set.add_bundle(RecordingBundle {
        tools: Vec::new(),
        shutdown: shutdown.clone(),
    });

    tool_set.shutdown().await;

    assert!(shutdown.load(Ordering::SeqCst));
}

#[cfg(unix)]
#[derive(Debug)]
struct RecordingApprovals {
    requests: Mutex<Vec<ApprovalRequest>>,
}

#[cfg(unix)]
impl ApprovalHandler for RecordingApprovals {
    fn request<'a>(&'a self, request: ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async move {
            self.requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(request);
            ApprovalDecision::Deny {
                reason: "host rejected process execution".into(),
            }
        })
    }
}

#[cfg(unix)]
#[tokio::test]
async fn ambiguous_shell_input_reaches_approval_as_structured_process_facts() {
    let root = tempfile::tempdir().unwrap();
    let command = "touch should-not-exist; printf '%s' '$TOKEN; && | $(touch quoted-not-exist)'";
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        [
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                ToolCall::new(
                    "shell-1".into(),
                    "bash".into(),
                    json!({"command": command, "timeout_seconds": 9}),
                ),
            )])),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "denial handled".into(),
            )])),
        ],
    );
    let approvals = Arc::new(RecordingApprovals {
        requests: Mutex::new(Vec::new()),
    });
    let config = Config {
        max_output_bytes: 777,
        // RTK rewriting before approval is covered by the shell adapter's own
        // test; keep this one independent of an `rtk` on PATH.
        rtk: false,
        ..Config::default()
    };
    // Snapshot before the run: the provider registry is process-global and a
    // concurrent test (or the host's ~/.rho config) may intern more hosts later.
    let expected_environment =
        ProcessEnvironment::inherit_except(rho_providers::credential_env_vars());
    let tool_set = AppToolSet::new(
        crate::tools::sessions::bundle,
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::default(),
    );
    let bash = tool_set
        .tools()
        .iter()
        .find(|tool| tool.spec().name == "bash")
        .unwrap()
        .clone();
    let mut builder = Rho::builder()
        .provider(provider)
        .workspace(Workspace::new(root.path()).unwrap())
        .workspace_policy(
            ScopedWorkspacePolicy::new()
                .allow_processes()
                .require_process_approval(),
        )
        .approval_handler_shared(approvals.clone());
    builder = builder.tool_shared(bash);
    let runtime = builder.build().unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session.start(UserInput::text("run it")).await.unwrap();
    let mut failure = None;
    while let Some(event) = run.next_event().await {
        match event {
            RunEvent::ToolFinished {
                result: ToolCompletion::Failure(tool_failure),
                ..
            } => failure = Some(tool_failure),
            RunEvent::Completed { outcome } => {
                assert_eq!(outcome.text(), "denial handled");
                break;
            }
            _ => {}
        }
    }

    let failure = failure.unwrap();
    assert_eq!(failure.kind(), ToolErrorKind::PolicyDenied);
    assert!(failure.message().contains("process capability denied"));
    assert!(!root.path().join("should-not-exist").exists());

    let requests = approvals
        .requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(
        request.capability().source(),
        &CapabilitySource::built_in_tool("bash")
    );
    let CapabilityOperation::ExecuteProcess(execution) = request.capability().operation() else {
        panic!("expected process approval");
    };
    assert_eq!(
        execution.working_directory(),
        root.path().canonicalize().unwrap()
    );
    assert_eq!(
        execution.invocation().executable_path(),
        std::path::Path::new("bash")
    );
    assert_eq!(execution.invocation().arguments(), ["-lc"]);
    assert_eq!(execution.invocation().shell_command(), Some(command));
    assert_eq!(execution.environment(), &expected_environment);
    assert_eq!(execution.output_limits().max_output_bytes(), 777);
    assert_eq!(execution.output_limits().timeout().unwrap().as_secs(), 9);
    assert!(!format!("{request:?}").contains("$TOKEN"));
    drop(requests);

    let diagnostics = runtime.diagnostics();
    let bash = diagnostics
        .tools()
        .iter()
        .find(|tool| tool.name() == "bash")
        .unwrap();
    assert_eq!(bash.origin(), ToolOrigin::BuiltIn);
    assert_eq!(bash.capabilities(), [CapabilityKind::Process]);
    assert_eq!(
        diagnostics
            .approval_audit()
            .iter()
            .map(|record| (record.capability(), record.decision()))
            .collect::<Vec<_>>(),
        [(CapabilityKind::Process, ApprovalAuditDecision::DeniedByHost)]
    );
    assert!(!format!("{diagnostics:?}").contains("$TOKEN"));
}

#[cfg(unix)]
#[tokio::test]
async fn sdk_shell_tools_stream_live_output_as_progress_events() {
    let root = tempfile::tempdir().unwrap();
    // The command holds until the test saw its output live, so the progress
    // event cannot be the final flush.
    let gate = root.path().join("go");
    let command = format!(
        "printf 'live-marker\\n'; while [ ! -e '{}' ]; do sleep 0.01; done",
        gate.display()
    );
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        [
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                ToolCall::new(
                    "shell-1".into(),
                    "bash".into(),
                    json!({ "command": command }),
                ),
            )])),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )])),
        ],
    );
    let mut builder = Rho::builder()
        .provider(provider)
        .workspace(Workspace::new(root.path()).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes());
    builder = builder.tool_shared(rho_tools::shell_tool(
        rho_tools::ShellToolOptions::new().max_output_bytes(12_000),
    ));
    let runtime = builder.build().unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session.start(UserInput::text("run it")).await.unwrap();
    let mut progress_messages = Vec::new();
    let tripwire = std::time::Duration::from_secs(30);
    tokio::time::timeout(tripwire, async {
        while let Some(event) = run.next_event().await {
            if let RunEvent::ToolUpdated { progress, .. } = event {
                if progress.message().contains("live-marker") {
                    std::fs::write(&gate, "").unwrap();
                }
                progress_messages.push(progress.message().to_string());
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!("the run did not finish within {tripwire:?}: {progress_messages:?}")
    });
    run.outcome().await.unwrap();

    assert!(
        progress_messages
            .iter()
            .any(|message| message.contains("live-marker")),
        "expected live output in progress events: {progress_messages:?}"
    );
}

#[tokio::test]
async fn sdk_skill_tool_loads_discovered_skill_outside_workspace_root() {
    let root = tempfile::tempdir().unwrap();
    let workspace_root = root.path().join("project/workspace");
    let skill_dir = root.path().join("project/.agents/skills/ancestor-skill");
    std::fs::create_dir_all(root.path().join("project/.git")).unwrap();
    std::fs::create_dir_all(&workspace_root).unwrap();
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: ancestor-skill\ndescription: ancestor skill\n---\nancestor body\n",
    )
    .unwrap();

    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        [
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                ToolCall::new(
                    "skill-1".into(),
                    "skill".into(),
                    json!({"name": "ancestor-skill"}),
                ),
            )])),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )])),
        ],
    );
    let config = Config::default();
    let tool_set = AppToolSet::new(
        crate::tools::sessions::bundle,
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::default(),
    );
    let skill = tool_set
        .tools()
        .iter()
        .find(|tool| tool.spec().name == "skill")
        .unwrap()
        .clone();
    let mut builder = Rho::builder()
        .provider(provider)
        .workspace(Workspace::new(&workspace_root).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_skills());
    builder = builder.tool_shared(skill);
    let runtime = builder.build().unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session.start(UserInput::text("load it")).await.unwrap();
    let mut output = None;
    while let Some(event) = run.next_event().await {
        if let RunEvent::ToolFinished {
            result: ToolCompletion::Completed(completion),
            ..
        } = event
        {
            output = Some(completion.content().to_string());
        }
    }
    run.outcome().await.unwrap();

    let output = output.unwrap();
    assert!(output.contains("Loaded skill: ancestor-skill"));
    assert!(output.lines().any(|line| {
        line.starts_with("Source: ")
            && line.ends_with("/project/.agents/skills/ancestor-skill/SKILL.md")
    }));
    assert!(output.lines().any(|line| {
        line.starts_with("References are relative to ")
            && line.ends_with("/project/.agents/skills/ancestor-skill.")
    }));
    assert!(output.ends_with("/project/.agents/skills/ancestor-skill.\n\nancestor body\n"));
}

#[tokio::test]
async fn sdk_skill_tool_rejects_model_invocation_of_user_only_skill() {
    let root = tempfile::tempdir().unwrap();
    let skill_dir = root.path().join(".agents/skills/manual-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: manual-skill\ndescription: manual skill\ndisable-model-invocation: true\n---\nmanual body\n",
    )
    .unwrap();
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        [
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                ToolCall::new(
                    "skill-1".into(),
                    "skill".into(),
                    json!({"name": "manual-skill"}),
                ),
            )])),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )])),
        ],
    );
    let config = Config::default();
    let tool_set = AppToolSet::new(
        crate::tools::sessions::bundle,
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::default(),
    );
    let skill = tool_set
        .tools()
        .iter()
        .find(|tool| tool.spec().name == "skill")
        .unwrap()
        .clone();
    let runtime = Rho::builder()
        .provider(provider)
        .workspace(Workspace::new(root.path()).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_skills())
        .tool_shared(skill)
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session.start(UserInput::text("load it")).await.unwrap();
    let mut failure = None;
    while let Some(event) = run.next_event().await {
        if let RunEvent::ToolFinished {
            result: ToolCompletion::Failure(tool_failure),
            ..
        } = event
        {
            failure = Some(tool_failure);
        }
    }
    run.outcome().await.unwrap();

    let failure = failure.expect("model-requested skill should fail");
    assert_eq!(failure.kind(), ToolErrorKind::PolicyDenied);
    assert_eq!(
        failure.message(),
        "skill 'manual-skill' requires direct user invocation"
    );
}

#[tokio::test]
async fn sdk_skill_tool_loads_embedded_agent_creator_without_workspace() {
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("done".into()),
        ]))],
    );
    let config = Config::default();
    let tool_set = AppToolSet::new(
        crate::tools::sessions::bundle,
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::default(),
    );
    let skill = tool_set
        .tools()
        .iter()
        .find(|tool| tool.spec().name == "skill")
        .unwrap()
        .clone();
    let mut builder = Rho::builder()
        .provider(provider)
        .workspace_policy(ScopedWorkspacePolicy::new().allow_skills());
    builder = builder.tool_shared(skill);
    let runtime = builder.build().unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session
        .start_with_tool_call(
            UserInput::text("/skill:rho-agent-creator"),
            ToolCall::new(
                "skill-creator-1".into(),
                "skill".into(),
                json!({"name": "rho-agent-creator"}),
            ),
        )
        .await
        .unwrap();
    let mut output = None;
    while let Some(event) = run.next_event().await {
        if let RunEvent::ToolFinished {
            result: ToolCompletion::Completed(completion),
            ..
        } = event
        {
            output = Some(completion.content().to_string());
        }
    }
    run.outcome().await.unwrap();

    assert!(output
        .as_deref()
        .is_some_and(|content| content.contains("questionnaire")));
}

#[test]
fn security_declarations_distinguish_network_builtins_from_host_tools() {
    let config = Config::with_test_model();
    let tool_set = AppToolSet::new(
        crate::tools::sessions::bundle,
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::new(capabilities(&["web_search", "rho", "todo"])),
    );
    let security = |name: &str| {
        tool_set
            .tools()
            .iter()
            .find(|tool| tool.spec().name == name)
            .expect("selected tool")
            .security()
    };

    let web_search = security("web_search");
    assert_eq!(web_search.origin(), ToolOrigin::BuiltIn);
    assert_eq!(web_search.capabilities(), [CapabilityKind::Network]);
    for name in ["rho", "todo"] {
        let security = security(name);
        assert_eq!(security.origin(), ToolOrigin::BuiltIn);
        assert!(security.capabilities().is_empty());
    }
}

// Covers: /advisor must immediately add/remove the tool in execution, nesting,
// and discovery without a getter refresh, disturbing other tools, or dropping
// the configured model.
// Owner: application tool registry.
#[test]
fn advisor_registration_toggles_without_rebuilding_the_tool_set() {
    let config = Config::default();
    let store = AdvisorSessionStore::new();
    let mut tools = AppToolSet::new(
        crate::tools::sessions::bundle,
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::new(capabilities(&["advisor", "read_file"])).advisor(store),
    );
    let without_advisor = tools.unfiltered_names().collect::<Vec<_>>();

    assert!(!tools.advisor_registered());
    assert!(!without_advisor.iter().any(|name| name == "advisor"));

    for (requested, changed, expected) in [
        (true, true, true),
        (true, false, true),
        (false, true, false),
        (false, false, false),
    ] {
        assert_eq!(
            tools.set_advisor_registered(requested),
            changed,
            "requested={requested}"
        );
        assert_eq!(
            tools.advisor_registered(),
            expected,
            "requested={requested}"
        );
        assert_eq!(tools.contains("advisor"), expected, "requested={requested}");
    }

    assert_eq!(
        tools.unfiltered_names().collect::<Vec<_>>(),
        without_advisor
    );
    // The store outlives the registration, so turning the mode back on keeps
    // the model the user already chose.
    assert!(tools.advisor().is_some());
}

// Covers: Auto preference advertises the provider-preferred format at construction.
// Owner: application tool registry.
#[test]
fn auto_edit_tool_constructs_the_preferred_provider_format() {
    let config = Config {
        edit_tool: crate::config::EditTool::Auto,
        ..Config::with_model("anthropic", "claude-opus-4-8", "anthropic-api-key")
    };
    let tools = AppToolSet::new(
        crate::tools::sessions::bundle,
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::new(capabilities(&["edit", "read_file"])),
    );
    assert!(tools.contains("str_replace"));
    assert!(!tools.contains("edit"));
    assert!(!tools.contains("apply_patch"));
}

// Covers: a session that forgets what its agent saw of a file when it is
// resumed or forked, so the agent's next `write` wipes out a change.
// Owner: application tool registry.
#[tokio::test]
async fn resumed_and_forked_sessions_remember_the_files_they_saw() {
    use rho_sdk::{ToolHost, ToolHostCall};

    let root = tempfile::tempdir().unwrap();
    let notes = root.path().join("notes.md");
    std::fs::write(&notes, "one\n").unwrap();
    let stored = crate::session::Session::create_in_root(root.path(), root.path()).unwrap();
    let config = Config::default();
    let tools = || {
        AppToolSet::new(
            crate::tools::sessions::bundle,
            &config,
            RuntimeDiagnostics::new(&config),
            ToolSetOptions::new(capabilities(&["read_file", "write"])),
        )
    };
    let call = async |tools: &AppToolSet, name: &str, arguments| {
        let mut host = ToolHost::builder()
            .workspace(Workspace::new(root.path()).unwrap())
            .workspace_policy(
                ScopedWorkspacePolicy::new()
                    .allow_read_paths()
                    .allow_write_paths(),
            );
        for tool in tools.tools() {
            host = host.tool_shared(Arc::clone(tool));
        }
        let host = host.build().unwrap();
        host.invoke(ToolHostCall::new(name, arguments))
            .await
            .is_ok()
    };
    let write = json!({"path": "notes.md", "content": "agent\n"});

    let first = tools();
    first.bind_storage(Some(&stored));
    let read = call(&first, "read_file", json!({"path": "notes.md"})).await;
    std::fs::write(&notes, "mine\n").unwrap();
    let resumed = tools();
    resumed.bind_storage(Some(&stored));
    let fork = tools();
    fork.inherit_seen_files(&stored);

    assert_eq!(
        (
            read,
            call(&resumed, "write", write.clone()).await,
            call(&fork, "write", write).await,
            std::fs::read_to_string(&notes).unwrap(),
        ),
        (true, false, false, "mine\n".to_string())
    );
}
