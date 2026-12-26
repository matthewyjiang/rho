use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_sdk::SystemPrompt;

use crate::{
    agent::{
        AgentDefinition, AgentId, AgentRuntimeSpec, ModelPolicy, PromptPolicy, ToolCapability,
        ToolPolicy, ADVISOR_AGENT_ID,
    },
    app::agent_binding::{AgentBinder, AgentInvocation, AgentRole},
    config::Config,
    diagnostics::RuntimeDiagnostics,
};

use super::{assemble_tools_and_prompt, ModelSettles, ToolsAndPromptOptions};

/// Tripwire for an assembly that finishes at once unless it waits on
/// something it should not.
const TEST_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

fn advisor_config(advisor_mode: bool, with_model: bool) -> Config {
    let mut config = Config {
        advisor_mode,
        ..Config::with_test_model()
    };
    if with_model {
        config.set_internal_agent_model(
            ADVISOR_AGENT_ID,
            "anthropic".into(),
            "claude-test".into(),
            "api-key".into(),
        );
    }
    config
}

fn bound_agent(config: &Config) -> crate::app::agent_binding::BoundAgent {
    AgentBinder::bind(
        Arc::new(AgentDefinition {
            id: AgentId::new("test").unwrap(),
            description: "test".into(),
            prompt: PromptPolicy::Extend(String::new()),
            runtime: AgentRuntimeSpec::Rho {
                tools: ToolPolicy::Allow(
                    [ToolCapability::Advisor, ToolCapability::ReadFile]
                        .into_iter()
                        .collect(),
                ),
                model: ModelPolicy::Inherit,
                reasoning: None,
            },
            starter_hears: crate::agent::StarterHears::TurnEnds,
            session_model: crate::agent::SessionModel::StartedSessions,
            compact_when_quiet: false,
        }),
        AgentInvocation {
            role: AgentRole::InteractiveRoot,
            available_tools: crate::agent::AgentCapabilities::all_host_tools(),
        },
        config,
    )
    .unwrap()
}

async fn assemble(config: &Config, cwd: &std::path::Path) -> (bool, String) {
    assemble_awaiting_catalog(config, cwd, /*await_catalog_names*/ false).await
}

async fn assemble_awaiting_catalog(
    config: &Config,
    cwd: &std::path::Path,
    await_catalog_names: bool,
) -> (bool, String) {
    let diagnostics = RuntimeDiagnostics::new(config);
    let agent = bound_agent(config);
    let assembled = assemble_tools_and_prompt(ToolsAndPromptOptions {
        model_settles: ModelSettles::AtOpen,
        config,
        config_path: cwd.join("config.toml"),
        cwd,
        no_system_prompt: false,
        no_tools: false,
        no_subagents: true,
        questionnaire_enabled: false,
        surfaces: None,
        pull_requests: None,
        triggers: None,
        browser: None,
        mcp_elicitation: crate::tools::mcp::McpElicitationSupport::Unavailable,
        session_secret_asks: crate::tools::request_secret::SessionSecretAsks::Unavailable,
        tool_source_attach: super::ToolSourceAttach::Connect,
        mcp_authorization: crate::tools::mcp::McpAuthorizationMode::NonInteractive,
        await_catalog_names,
        defer_tool_sources: false,
        diagnostics: &diagnostics,
        agent: &agent,
        added_dirs: &Default::default(),
        process_keep_warm: crate::tools::process::KeepWarmOffer::Hidden,
        environment: Default::default(),
        subagent_pool: crate::app::subagent_pool::SubagentPool::Own,
        host_prompt: None,
        system_prompt_suffix: None,
    })
    .await
    .unwrap();
    let tools = assembled.tools;
    let prompt = assembled.prompt.system;
    let registered = tools.advisor_registered();
    let text = match prompt {
        SystemPrompt::Custom(text) => text,
        SystemPrompt::None => String::new(),
        _ => String::new(),
    };
    (registered, text)
}

// Covers: the advisor tool must appear only when advisor mode is on and an
// advisor model is configured. The system prompt does not depend on the mode.
// Owner: root tool/prompt assembly.
#[tokio::test]
async fn the_advisor_tool_needs_both_the_mode_and_a_model() {
    let cwd = tempfile::tempdir().unwrap();
    let cases = [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, true),
    ];

    for (advisor_mode, with_model, expected) in cases {
        let config = advisor_config(advisor_mode, with_model);

        let (registered, prompt) = assemble(&config, cwd.path()).await;
        // Toggling the mode mid-session must not require a different prompt.
        let (_, mode_off_prompt) = assemble(&advisor_config(false, with_model), cwd.path()).await;

        assert_eq!(
            registered, expected,
            "advisor_mode={advisor_mode} with_model={with_model}"
        );
        assert_eq!(
            prompt, mode_off_prompt,
            "system prompt must stay advisor-agnostic; advisor_mode={advisor_mode} with_model={with_model}"
        );
    }
}

// Covers: the advisor must review the prompt the executor actually runs with.
// Owner: root tool/prompt assembly.
#[tokio::test]
async fn the_advisor_receives_the_executor_system_prompt() {
    let cwd = tempfile::tempdir().unwrap();
    let config = advisor_config(true, true);
    let diagnostics = RuntimeDiagnostics::new(&config);
    let agent = bound_agent(&config);

    let assembled = assemble_tools_and_prompt(ToolsAndPromptOptions {
        model_settles: ModelSettles::AtOpen,
        config: &config,
        config_path: cwd.path().join("config.toml"),
        cwd: cwd.path(),
        no_system_prompt: false,
        no_tools: false,
        no_subagents: true,
        questionnaire_enabled: false,
        surfaces: None,
        pull_requests: None,
        triggers: None,
        browser: None,
        mcp_elicitation: crate::tools::mcp::McpElicitationSupport::Unavailable,
        session_secret_asks: crate::tools::request_secret::SessionSecretAsks::Unavailable,
        tool_source_attach: super::ToolSourceAttach::Connect,
        mcp_authorization: crate::tools::mcp::McpAuthorizationMode::NonInteractive,
        await_catalog_names: false,
        defer_tool_sources: false,
        diagnostics: &diagnostics,
        agent: &agent,
        added_dirs: &Default::default(),
        process_keep_warm: crate::tools::process::KeepWarmOffer::Hidden,
        environment: Default::default(),
        subagent_pool: crate::app::subagent_pool::SubagentPool::Own,
        host_prompt: None,
        system_prompt_suffix: None,
    })
    .await
    .unwrap();
    let tools = assembled.tools;
    let prompt = assembled.prompt.system;

    let SystemPrompt::Custom(text) = prompt else {
        panic!("expected a custom system prompt");
    };
    let store = tools.advisor().expect("advisor store");
    assert_eq!(store.system_prompt(), Some(text));
}

// Covers: the assembled system prompt names the model this run actually bound,
// so an agent that pins its own model is told that model, not the host's.
// Owner: root tool/prompt assembly.
#[tokio::test]
async fn the_assembled_prompt_names_the_bound_model() {
    let cwd = tempfile::tempdir().unwrap();
    let config = Config::with_model("openai", "gpt-5.6-sol", "api-key");

    let (_, prompt) = assemble(&config, cwd.path()).await;

    // The seam, not the wording: the bound model reaches the assembled prompt.
    assert!(prompt.contains("openai/gpt-5.6-sol"), "{prompt}");
}

// Covers: `await_catalog_names` must decide whether assembly blocks on a stuck
// models.dev hydrate. Interactive passes false to keep the first frame free;
// this pins the flag itself, so making it a no-op fails here.
// Owner: root tool/prompt assembly
// On a paused clock: a case that waits on the held hydrate leaves the
// runtime idle, so TEST_BUDGET passes at once.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn await_catalog_names_decides_whether_assembly_waits_for_a_hydrate() {
    let catalog = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let _cache =
        rho_providers::model::models_dev::ModelsDevCacheDirGuard::new(catalog.path().to_path_buf());
    // Held for the whole test, so the hydrate every case would await never lands.
    let _lock = rho_providers::model::models_dev::catalog_hydrate_lock_for_tests()
        .lock()
        .await;
    let config = Config::with_test_model();

    for (await_catalog_names, finishes) in [(false, true), (true, false)] {
        let assembled = tokio::time::timeout(
            TEST_BUDGET,
            assemble_awaiting_catalog(&config, cwd.path(), await_catalog_names),
        )
        .await;

        assert_eq!(
            assembled.is_ok(),
            finishes,
            "await_catalog_names = {await_catalog_names}"
        );
    }
}

// Covers: interactive MCP connect must return a pending inventory instead of
// waiting on a slow stdio handshake.
// Owner: root tool/prompt assembly
#[tokio::test]
async fn deferred_mcp_connect_returns_pending_inventory_without_waiting() {
    use std::collections::BTreeMap;

    use crate::tools::mcp::{
        config::{McpConfig, McpSamplingPolicy, McpServerConfig, McpToolFilter, McpTransport},
        McpServerStatus,
    };

    let cwd = tempfile::tempdir().unwrap();
    let config = Config {
        mcp: McpConfig {
            servers: BTreeMap::from([(
                "slow".into(),
                McpServerConfig {
                    enabled: true,
                    tools: McpToolFilter::default(),
                    log_level: None,
                    sampling: McpSamplingPolicy::Deny,
                    transport: McpTransport::Stdio {
                        command: "sleep".into(),
                        args: vec!["120".into()],
                        cwd: None,
                        env: BTreeMap::new(),
                        env_from_env: BTreeMap::new(),
                        env_from_secret: Vec::new(),
                    },
                    filesystem: None,
                },
            )]),
            invalid_servers: Vec::new(),
        },
        ..Config::with_test_model()
    };
    let diagnostics = RuntimeDiagnostics::new(&config);
    let agent = bound_agent(&config);
    let assembled = tokio::time::timeout(
        TEST_BUDGET,
        assemble_tools_and_prompt(ToolsAndPromptOptions {
            model_settles: ModelSettles::AtOpen,
            config: &config,
            config_path: cwd.path().join("config.toml"),
            cwd: cwd.path(),
            no_system_prompt: false,
            no_tools: false,
            no_subagents: true,
            questionnaire_enabled: false,
            surfaces: None,
            pull_requests: None,
            triggers: None,
            browser: None,
            mcp_elicitation: crate::tools::mcp::McpElicitationSupport::Unavailable,
            session_secret_asks: crate::tools::request_secret::SessionSecretAsks::Unavailable,
            tool_source_attach: super::ToolSourceAttach::Connect,
            mcp_authorization: crate::tools::mcp::McpAuthorizationMode::NonInteractive,
            await_catalog_names: false,
            defer_tool_sources: true,
            diagnostics: &diagnostics,
            agent: &agent,
            added_dirs: &Default::default(),
            process_keep_warm: crate::tools::process::KeepWarmOffer::Hidden,
            environment: Default::default(),
            subagent_pool: crate::app::subagent_pool::SubagentPool::Own,
            host_prompt: None,
            system_prompt_suffix: None,
        }),
    )
    .await
    .expect("deferred MCP connect awaited the handshake past TEST_BUDGET (10 s)")
    .unwrap();
    assert_eq!(
        assembled
            .tools
            .mcp_report()
            .find("slow")
            .map(|server| server.status()),
        Some(McpServerStatus::Connecting)
    );
    let handle = assembled
        .pending_tool_sources
        .expect("deferred connect should leave a join handle");
    handle.abort();
}

// Covers: an interactive session whose only external tool source is an
// invalid OpenAPI source still defers, so the error reaches the transcript.
// Owner: root tool/prompt assembly
#[tokio::test]
async fn invalid_openapi_source_alone_still_reports_through_the_deferred_load() {
    use std::collections::BTreeMap;

    use crate::tools::openapi::config::{OpenApiConfig, OpenApiSourceConfig};

    let cwd = tempfile::tempdir().unwrap();
    let source: OpenApiSourceConfig = toml::from_str(
        r#"spec = "https://example.com/api.json"
auth = { type = "bearer", token_env = "TOKEN" }"#,
    )
    .unwrap();
    let config = Config {
        openapi: OpenApiConfig {
            sources: BTreeMap::from([("api".to_owned(), source)]),
        },
        ..Config::with_test_model()
    };
    let diagnostics = RuntimeDiagnostics::new(&config);
    let agent = bound_agent(&config);
    let assembled = assemble_tools_and_prompt(ToolsAndPromptOptions {
        model_settles: ModelSettles::AtOpen,
        config: &config,
        config_path: cwd.path().join("config.toml"),
        cwd: cwd.path(),
        no_system_prompt: false,
        no_tools: false,
        no_subagents: true,
        questionnaire_enabled: false,
        surfaces: None,
        pull_requests: None,
        triggers: None,
        browser: None,
        mcp_elicitation: crate::tools::mcp::McpElicitationSupport::Unavailable,
        session_secret_asks: crate::tools::request_secret::SessionSecretAsks::Unavailable,
        tool_source_attach: super::ToolSourceAttach::Connect,
        mcp_authorization: crate::tools::mcp::McpAuthorizationMode::NonInteractive,
        await_catalog_names: false,
        defer_tool_sources: true,
        diagnostics: &diagnostics,
        agent: &agent,
        added_dirs: &Default::default(),
        process_keep_warm: crate::tools::process::KeepWarmOffer::Hidden,
        environment: Default::default(),
        subagent_pool: crate::app::subagent_pool::SubagentPool::Own,
        host_prompt: None,
        system_prompt_suffix: None,
    })
    .await
    .unwrap();
    let loaded = assembled
        .pending_tool_sources
        .expect("a failed source should still defer")
        .await
        .unwrap();
    assert_eq!(
        loaded.openapi.report.errors,
        vec![
            "could not load OpenAPI source `api`: source `api` sends credentials or headers, \
             so it needs a `base_url`: they go only to that origin"
                .to_owned()
        ]
    );
}

// Covers: transient MCP status never enters a cached prompt, and hydration
// refreshed twice equals one assembled from the final report alone.
// Owner: app MCP prompt assembly seam.
#[test]
fn deferred_mcp_catalog_replaces_startup_status() {
    use crate::tools::mcp::report::{
        ConnectedServerReport, McpServerReport, McpSessionReport, McpTransportSummary,
    };
    let cwd = tempfile::tempdir().unwrap();
    let make_template = || {
        crate::prompt::system_prompt_template_with_plugin_skills(&[], cwd.path(), None, Vec::new())
    };
    let running = crate::model_identity::PromptModel::Rho {
        provider: "test".into(),
        model: "test".into(),
    };
    let mut deferred = make_template();
    let report = McpSessionReport {
        servers: vec![McpServerReport::connecting(
            "docs",
            &stdio_server("fixture", Vec::new()),
        )],
        ..Default::default()
    };
    let before = deferred.render(&running, None);
    deferred.replace_tool_sources(&report, &Default::default(), &Default::default());
    let connecting = deferred.render(&running, None);
    assert_eq!(
        (connecting.text, connecting.sources),
        (before.text, before.sources)
    );
    let report = McpSessionReport {
        servers: vec![McpServerReport::connected(ConnectedServerReport {
            identity: "docs".into(),
            transport: McpTransportSummary::Stdio {
                command: "fixture".into(),
                args: Vec::new(),
            },
            tools: Vec::new(),
            instructions: Some("server guidance".into()),
            live: Default::default(),
            filtered_out_count: 0,
            collision_skipped_count: 0,
        })],
        ..Default::default()
    };
    deferred.replace_tool_sources(&report, &Default::default(), &Default::default());
    deferred.replace_tool_sources(&report, &Default::default(), &Default::default());
    let mut immediate = make_template();
    immediate.replace_tool_sources(&report, &Default::default(), &Default::default());
    let deferred = deferred.render(&running, None);
    let immediate = immediate.render(&running, None);
    assert_eq!(
        (deferred.text, deferred.sources),
        (immediate.text, immediate.sources)
    );
}

fn stdio_server(command: &str, args: Vec<String>) -> crate::tools::mcp::config::McpServerConfig {
    use crate::tools::mcp::config::{
        McpSamplingPolicy, McpServerConfig, McpToolFilter, McpTransport,
    };
    use std::collections::BTreeMap;

    McpServerConfig {
        enabled: true,
        tools: McpToolFilter::default(),
        log_level: None,
        sampling: McpSamplingPolicy::Deny,
        transport: McpTransport::Stdio {
            command: command.into(),
            args,
            cwd: None,
            env: BTreeMap::new(),
            env_from_env: BTreeMap::new(),
            env_from_secret: Vec::new(),
        },
        filesystem: None,
    }
}

// Covers: ToolSourceAttach::None must drop user and plugin MCP so an aside cannot
// inherit Agent Plugin servers through assemble_tools_and_prompt.
// Owner: root tool/prompt assembly
#[test]
fn mcp_attach_none_drops_user_and_plugin_servers() {
    use std::collections::BTreeMap;

    use crate::tools::mcp::config::McpConfig;

    use super::{mcp_config_for_attach, ToolSourceAttach};

    let config = Config {
        mcp: McpConfig {
            servers: BTreeMap::from([("user".into(), stdio_server("sleep", vec!["120".into()]))]),
            invalid_servers: Vec::new(),
        },
        ..Config::with_test_model()
    };
    let plugin = McpConfig {
        servers: BTreeMap::from([("plugin".into(), stdio_server("sleep", vec!["120".into()]))]),
        invalid_servers: Vec::new(),
    };

    let connected = mcp_config_for_attach(&config, plugin.clone(), ToolSourceAttach::Connect);
    pretty_assertions::assert_eq!(
        connected.servers.keys().cloned().collect::<Vec<_>>(),
        vec!["plugin".to_string(), "user".to_string()]
    );

    let none = mcp_config_for_attach(&config, plugin, ToolSourceAttach::None);
    pretty_assertions::assert_eq!(none.servers.is_empty(), true);
    pretty_assertions::assert_eq!(none.invalid_servers.is_empty(), true);
}

// Covers: a session without a prompt template lays out the host's prompt as
// a template does: an override takes the agent's place, an appended section
// follows the agent's prompt and the host process's suffix, and without
// Rho's prompt or an agent's the host's text stands alone.
// Owner: prompt assembly for untemplated sessions.
#[test]
fn untemplated_prompts_apply_the_host_prompt_as_templates_do() {
    use crate::prompt::{HostPrompt, HostPromptMode};

    let host = |mode| HostPrompt {
        mode,
        text: "host".into(),
    };
    let append = host(HostPromptMode::Append);
    let override_ = host(HostPromptMode::Override);
    let cases = [
        (Some("agent"), None, None, Some("agent")),
        (None, None, Some("suffix"), None),
        (
            Some("agent"),
            Some(&append),
            Some("suffix"),
            Some("agent\n\nsuffix\n\n# Host instructions\n\nhost\n"),
        ),
        (
            Some("agent"),
            Some(&override_),
            Some("suffix"),
            Some("host\n\nsuffix"),
        ),
        (None, Some(&append), None, Some("host")),
        (None, Some(&override_), None, Some("host")),
        (Some(""), None, None, Some("You are a coding agent.")),
        (Some(""), Some(&append), None, Some("host")),
    ];
    for (replacing, host, suffix, expected) in cases {
        let prompt = super::untemplated_prompt(replacing, host, suffix);
        let text = match prompt.system {
            SystemPrompt::Custom(text) => Some(text),
            _ => None,
        };
        assert_eq!(
            text.as_deref(),
            expected,
            "{replacing:?} {host:?} {suffix:?}"
        );
    }
}
