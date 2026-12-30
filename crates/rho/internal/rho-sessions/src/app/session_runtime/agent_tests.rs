use std::{path::Path, sync::Mutex};

use pretty_assertions::assert_eq;
use rho_sdk::{model::Message, UserInput};

use super::{bind_delegated_agent, loaded_agent, loaded_agent_with, AgentTask};
use crate::{
    agent::{
        AgentCapabilities, AgentCatalog, AgentDefinition, AgentId, AgentRuntimeSpec, ModelPolicy,
        ToolCapability, ToolPolicy,
    },
    app::session_runtime::{
        test_support::{idle_built, idle_runtime, root_agent},
        CommandRejected, SessionPermission,
    },
    config::mcp::{McpConfig, McpSamplingPolicy, McpServerConfig, McpToolFilter, McpTransport},
    config::Config,
    session::Session as StoredSession,
};
use rho_other_agents::permission::PermissionMode;
use rho_other_agents::prompt_policy::PromptPolicy;

fn launch_config() -> Config {
    Config {
        permission_mode: PermissionMode::Bypass,
        ..Config::with_model("test", "launch-model", "none")
    }
}

/// MCP config with one stdio server, `name`.
fn mcp_server(name: &str) -> McpConfig {
    McpConfig {
        servers: [(
            name.to_owned(),
            McpServerConfig {
                enabled: true,
                tools: McpToolFilter::default(),
                log_level: None,
                sampling: McpSamplingPolicy::Deny,
                transport: McpTransport::Stdio {
                    command: name.to_owned(),
                    args: Vec::new(),
                    cwd: None,
                    env: Default::default(),
                    env_from_env: Default::default(),
                    env_from_secret: Vec::new(),
                },
                filesystem: None,
            },
        )]
        .into(),
        invalid_servers: Vec::new(),
    }
}

// Covers: a reloaded child must come back with its delegated tool boundary,
// never the root's, even when it shares the launch agent's id; a root session
// stays the launch agent without looking up a definition, so a reopened
// workflow node keeps the binding frozen at plan time even when a definition
// of the same id differs; a child whose definition changed binds the current
// one, its tools included, with the instructions it was rebound with.
// Owner: session runtime load agent selection.
#[test]
fn load_restores_the_child_binding() {
    let cwd = tempfile::tempdir().unwrap();
    let agents = cwd.path().join(".agents/agents");
    std::fs::create_dir_all(&agents).unwrap();
    let config = launch_config();
    let launch_agent = root_agent(&config);
    // Same id as the launch agent, so only the persisted role tells them apart.
    let file = agents.join(format!("{}.md", launch_agent.id()));
    std::fs::write(
        &file,
        "---\ndescription: Loaded child\ntools: [read_file, agent]\n---\nInspect files\n",
    )
    .unwrap();
    let catalog = || {
        Ok(AgentCatalog::discover_with_home(
            cwd.path(),
            /*home*/ None,
        )?)
    };
    let definitions = catalog().unwrap();
    let definition = &definitions
        .find(launch_agent.id().as_str())
        .unwrap()
        .definition;
    let session = |root: &Path| {
        StoredSession::create_in_root_with_agent(
            root,
            cwd.path(),
            launch_agent.id().as_str(),
            &launch_agent.fingerprint().to_string(),
        )
        .unwrap()
    };
    let child_root = tempfile::tempdir().unwrap();
    let child = session(child_root.path());
    child
        .rebind_fresh_delegated_agent(
            &crate::session::SavedAgent {
                prompt: Some(definition.prompt.clone()),
                ..crate::session::SavedAgent::named(
                    definition.id.as_str(),
                    &definition.fingerprint().to_string(),
                )
            },
            /*initial_snapshot*/ None,
        )
        .unwrap();

    let (agent, _) = loaded_agent(
        &launch_agent,
        &child,
        config.clone(),
        catalog,
        &crate::credential_store::AppCredentialStore,
    )
    .unwrap();
    assert_eq!(agent.fingerprint(), definition.fingerprint());
    assert_eq!(
        agent.rho_capabilities(),
        Some(&AgentCapabilities::new([ToolCapability::ReadFile].into()))
    );

    let root_dir = tempfile::tempdir().unwrap();
    let root = session(root_dir.path());
    let (agent, _) = loaded_agent(
        &launch_agent,
        &root,
        config.clone(),
        || panic!("a root session runs as its launch agent, never a looked-up definition"),
        &crate::credential_store::AppCredentialStore,
    )
    .unwrap();
    assert_eq!(agent.fingerprint(), launch_agent.fingerprint());

    std::fs::write(
        &file,
        "---\ndescription: Loaded child\ntools: [read_file, write]\n---\nInspect everything\n",
    )
    .unwrap();
    let changed = catalog()
        .unwrap()
        .find(launch_agent.id().as_str())
        .unwrap()
        .definition
        .clone();
    let mut bound = None;
    let _ = loaded_agent_with(
        &launch_agent,
        &child,
        config,
        catalog,
        |definition, _, _, _| {
            bound = Some(definition);
            anyhow::bail!("only the definition it binds matters here")
        },
    );
    assert_eq!(
        bound,
        Some(AgentDefinition {
            prompt: PromptPolicy::Extend("Inspect files".into()),
            ..changed
        })
    );
}

// Covers: rebinding must not silently discard a conversation, including a
// loaded conversation whose completed-runs counter starts at zero.
// Owner: session runtime agent rebind.
#[tokio::test]
async fn rebind_rejects_nonfresh_sessions_without_replacing_them() {
    let cwd = tempfile::tempdir().unwrap();
    let config = launch_config();
    for (completed_runs, history) in [
        (0, vec![Message::user_text("retained conversation")]),
        (1, Vec::new()),
    ] {
        let mut runtime = idle_runtime(cwd.path(), &config).await;
        runtime.completed_runs = completed_runs;
        for message in history {
            runtime.built.session.append_message(message).unwrap();
        }
        let before = runtime.built.session.snapshot();
        let input = UserInput::text("task");
        let prompt = runtime.begin_prompt(&config).await.unwrap();
        let error = runtime
            .rebind_agent_with(
                &prompt,
                &AgentTask {
                    agent_id: "child".into(),
                    model_override: None,
                    input,
                },
                &config,
                |_| panic!("nonfresh sessions must not rebind"),
                |_, _, _| async { panic!("nonfresh sessions must not rebuild") },
            )
            .await
            .unwrap_err();
        drop(prompt);
        assert!(error.downcast_ref::<CommandRejected>().is_some());
        assert_eq!(runtime.built.session.snapshot(), before);
        runtime.shutdown().await;
    }
}

// Covers: an `/agent:` rebind must build the child with the host's MCP
// servers overlaid on the process config's, or the child loses the tools its
// host supplies.
// Owner: session runtime agent rebind.
#[tokio::test]
async fn rebind_keeps_the_host_mcp_servers() {
    let cwd = tempfile::tempdir().unwrap();
    let config = Config {
        mcp: mcp_server("config-docs"),
        ..launch_config()
    };
    let mut runtime = idle_runtime(cwd.path(), &config).await;
    runtime.host_mcp = mcp_server("host-docs");
    let launch_agent = runtime.build.launch.agent.clone();
    let child = AgentDefinition {
        id: AgentId::new("child").unwrap(),
        description: "child".into(),
        prompt: PromptPolicy::Extend("Inspect the requested files".into()),
        runtime: AgentRuntimeSpec::Rho {
            tools: ToolPolicy::All,
            model: ModelPolicy::Inherit,
            reasoning: None,
        },
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    };
    let built_with = Mutex::new(None);
    let prompt = runtime.begin_prompt(&config).await.unwrap();
    runtime
        .rebind_agent_with(
            &prompt,
            &AgentTask {
                agent_id: "child".into(),
                model_override: None,
                input: UserInput::text("task"),
            },
            &config,
            |base| {
                bind_delegated_agent(
                    child,
                    /*model_override*/ None,
                    &launch_agent,
                    base,
                    &crate::credential_store::AppCredentialStore,
                )
            },
            async |_, config, id| {
                *built_with.lock().unwrap() = Some(config.clone());
                let permission = SessionPermission {
                    mode: config.permission_mode,
                    writes: Default::default(),
                    workspace_root: cwd.path().to_path_buf(),
                };
                Ok((idle_built(&config, id).await, permission))
            },
        )
        .await
        .unwrap();
    drop(prompt);
    let built_with = built_with
        .into_inner()
        .unwrap()
        .expect("the rebind builds the child");
    assert_eq!(
        built_with
            .mcp
            .servers
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["config-docs", "host-docs"]
    );
    runtime.shutdown().await;
}

// Covers: a rejected first /agent: task must not commit a new agent and
// model before noticing the target cannot honor persistent reasoning.
// Owner: session runtime rebind transaction, using scripted providers.
#[tokio::test]
async fn persistent_rebind_rejects_an_incompatible_agent_before_installing_it() {
    use rho_sdk::{model::ModelIdentity, provider::ScriptedProvider};
    let root = tempfile::tempdir().unwrap();
    let config = launch_config();
    let provider = ScriptedProvider::new(
        ModelIdentity::new("openai", "openai-responses", "gpt-6.3-astra"),
        [],
    );
    let mut runtime =
        super::super::test_support::runtime_on(root.path(), &config, std::sync::Arc::new(provider))
            .await;
    runtime.set_persistent_reasoning(/*enabled*/ true).unwrap();
    let before = runtime.agent_id().clone();
    let launch_agent = runtime.build.launch.agent.clone();
    let child = AgentDefinition {
        id: AgentId::new("child").unwrap(),
        ..launch_agent.definition().clone()
    };
    let mut prompt = runtime.begin_prompt(&config).await.unwrap();
    let admitted = rho_sdk::provider::PersistentReasoningTurn::start();
    prompt.set_reasoning_turn(runtime.reasoning_turn(Some(admitted)).unwrap());
    let result = runtime
        .rebind_agent_with(
            &prompt,
            &AgentTask {
                agent_id: "child".into(),
                model_override: None,
                input: UserInput::text("task"),
            },
            &config,
            |base| {
                bind_delegated_agent(
                    child,
                    /*model_override*/ None,
                    &launch_agent,
                    base,
                    &crate::credential_store::AppCredentialStore,
                )
            },
            async |_, config, id| {
                let permission = SessionPermission {
                    mode: config.permission_mode,
                    writes: Default::default(),
                    workspace_root: root.path().to_path_buf(),
                };
                Ok((idle_built(&config, id).await, permission))
            },
        )
        .await;
    assert_eq!(
        (runtime.agent_id(), runtime.persistent_reasoning()),
        (&before, Some(true))
    );
    assert!(result.unwrap_err().is::<CommandRejected>());
    drop(prompt);
    runtime.shutdown().await;
}
