use super::*;
use crate::agent::{AgentRuntimeSpec, ModelPolicy, ModelSelection, ToolCapability, ToolPolicy};
use rho_other_agents::prompt_policy::PromptPolicy;
use rho_providers::credentials::{
    save_codex_tokens, save_provider_api_key, save_xai_tokens, CodexTokens, MemoryCredentialStore,
    XaiTokens,
};

fn capability_set(names: &[&str]) -> AgentCapabilities {
    AgentCapabilities::new(
        names
            .iter()
            .map(|name| ToolCapability::parse((*name).to_string()))
            .collect(),
    )
}

fn definition(tools: ToolPolicy) -> Arc<AgentDefinition> {
    Arc::new(AgentDefinition {
        id: AgentId::new("test").unwrap(),
        description: "test".into(),
        prompt: PromptPolicy::Extend("instructions".into()),
        runtime: AgentRuntimeSpec::Rho {
            tools,
            model: ModelPolicy::Inherit,
            reasoning: None,
        },
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    })
}

fn capabilities() -> AgentCapabilities {
    capability_set(&[
        "read_file",
        "write",
        "agent",
        "agents",
        "questionnaire",
        "todo",
    ])
}

fn credentials(available: &[&str]) -> MemoryCredentialStore {
    let store = MemoryCredentialStore::default();
    for auth in available {
        match *auth {
            "xai-oauth" => save_xai_tokens(
                &store,
                &XaiTokens {
                    access_token: "test-access-token".into(),
                    refresh_token: None,
                    expires_at_unix: None,
                    id_token: None,
                },
            ),
            "codex" => save_codex_tokens(
                &store,
                &CodexTokens {
                    access_token: "test-access-token".into(),
                    refresh_token: None,
                    id_token: None,
                    account_id: None,
                },
            ),
            auth => save_provider_api_key(&store, auth, "test-api-key"),
        }
        .unwrap();
    }
    store
}

// Covers: an agent that lists tools its session can't have still opens, with
// the rest; delegated children keep questionnaire only when the host offers it
// and never get recursive tools (including workflow, whose nodes are agents);
// and workflow agents lose orchestration and what needs a person or a later turn.
// Owner: delegated and workflow agent binding.
#[test]
fn bound_capabilities_narrow_by_role_and_what_the_host_offers() {
    let allow = |names: &[&str]| {
        ToolPolicy::Allow(
            names
                .iter()
                .map(|name| ToolCapability::parse((*name).to_string()))
                .collect(),
        )
    };
    let cases = [
        (
            "delegated all keeps an offered questionnaire",
            AgentRole::Delegated,
            ToolPolicy::All,
            capabilities(),
            &["read_file", "write", "questionnaire", "todo"][..],
        ),
        (
            "delegated allowlist keeps an offered questionnaire",
            AgentRole::Delegated,
            allow(&["read_file", "questionnaire"]),
            capabilities(),
            &["read_file", "questionnaire"][..],
        ),
        (
            "delegated allowlist omits an unoffered questionnaire",
            AgentRole::Delegated,
            allow(&["read_file", "questionnaire"]),
            capability_set(&["read_file", "write"]),
            &["read_file"][..],
        ),
        (
            "an agent that lists `agent` opens without subagents",
            AgentRole::DaemonRoot,
            allow(&["read_file", "agent", "browser"]),
            capability_set(&["read_file", "write"]),
            &["read_file"][..],
        ),
        (
            "an agent with a list opens without tools",
            AgentRole::AutomationRoot,
            allow(&["read_file", "shell"]),
            AgentCapabilities::default(),
            &[][..],
        ),
        (
            "delegated allowlist omits recursive tools",
            AgentRole::Delegated,
            allow(&["read_file", "agent", "agents", "advisor", "workflow"]),
            capability_set(&["read_file", "agent", "agents", "advisor", "workflow"]),
            &["read_file"][..],
        ),
        (
            "workflow drops orchestration and what needs a person",
            AgentRole::Workflow,
            ToolPolicy::All,
            capability_set(&[
                "read_file",
                "write",
                "agent",
                "agents",
                "questionnaire",
                "todo",
                "rho",
                "ui",
                "browser",
                "workflow",
            ]),
            &["read_file", "write", "todo", "rho"][..],
        ),
    ];
    for (label, role, tools, available_tools, expected) in cases {
        let bound = AgentBinder::bind(
            definition(tools),
            AgentInvocation {
                role,
                available_tools,
            },
            &Config::with_test_model(),
        )
        .unwrap();
        assert_eq!(
            bound.rho_capabilities(),
            Some(&capability_set(expected)),
            "{label}"
        );
    }
}

// Covers: resume must use frozen launch choices while current policy can only narrow them,
// and the session it saves names the plan's fingerprint, which reopening the node
// requires (`NodeSession::find`), not its stand-in definition's.
// Owner: frozen workflow agent binding.
#[test]
fn frozen_binding_does_not_rebind_and_narrows_current_policy() {
    let source = definition(ToolPolicy::All);
    let frozen = rho_workflow::ResolvedAgent {
        options: Default::default(),
        agent_id: source.id.to_string(),
        fingerprint: source.fingerprint().to_string(),
        runtime: rho_workflow::AgentRuntime::Rho,
        source_origin: "project".into(),
        trust_required: true,
        plugin_trust_required: false,
        prompt_policy: "replace:frozen".into(),
        provider: Some("anthropic".into()),
        model: Some("claude-sonnet-4-6".into()),
        reasoning: None,
        step_limit: 17,
        capabilities: ["read_file", "write", "workflow"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        permission_ceiling: "auto".into(),
        auth_profile: Some("anthropic".into()),
        fast: false,
        executable: None,
        executable_identity: None,
        arguments: Vec::new(),
    };
    let current = Config {
        permission_mode: rho_other_agents::permission::PermissionMode::Plan,
        ..Config::with_model("openai", "changed", "api-key")
    };
    let bound = AgentBinder::bind_frozen(&frozen, &current, &capabilities()).unwrap();

    assert_eq!(bound.prompt(), &PromptPolicy::Replace("frozen".into()));
    assert_eq!(bound.step_limit(), 17);
    assert_eq!(
        bound
            .rho_config()
            .unwrap()
            .expect_conversation_model()
            .provider,
        "anthropic"
    );
    assert_eq!(
        bound
            .rho_config()
            .unwrap()
            .expect_conversation_model()
            .model,
        "claude-sonnet-4-6"
    );
    assert_eq!(
        bound.rho_config().unwrap().permission_mode,
        rho_other_agents::permission::PermissionMode::Plan
    );
    assert_eq!(
        bound.rho_capabilities(),
        Some(&capability_set(&["read_file", "write"]))
    );
    assert_eq!(bound.saved().fingerprint, frozen.fingerprint);
}

// Covers: a frozen Bypass ceiling plus current Auto narrows to Auto and
// binds a claude-cli agent instead of erroring at the mapping boundary.
// Owner: frozen workflow agent binding
#[test]
fn frozen_claude_cli_bypass_ceiling_narrows_to_current_auto() {
    let source = claude_definition(ModelPolicy::Inherit);
    let frozen = rho_workflow::ResolvedAgent {
        options: Default::default(),
        agent_id: source.id.to_string(),
        fingerprint: source.fingerprint().to_string(),
        runtime: rho_workflow::AgentRuntime::ClaudeCli,
        source_origin: "project".into(),
        trust_required: true,
        plugin_trust_required: false,
        prompt_policy: "replace:frozen".into(),
        provider: None,
        model: Some("opus".into()),
        reasoning: None,
        step_limit: 9,
        capabilities: ["Read", "Bash(git status:*)"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        permission_ceiling: "bypass".into(),
        auth_profile: None,
        fast: false,
        executable: None,
        executable_identity: None,
        arguments: Vec::new(),
    };
    let current = Config {
        permission_mode: rho_other_agents::permission::PermissionMode::Auto,
        ..Config::default()
    };
    let bound = AgentBinder::bind_frozen(&frozen, &current, &capabilities()).unwrap();
    match bound.runtime() {
        BoundRuntime::ClaudeCli {
            model,
            tools,
            permission_mode,
            max_turns,
            ..
        } => {
            assert_eq!(model.as_deref(), Some("opus"));
            assert_eq!(
                tools.as_slice(),
                ["Bash(git status:*)".to_string(), "Read".to_string()].as_slice()
            );
            assert_eq!(
                *permission_mode,
                rho_other_agents::permission::PermissionMode::Auto
            );
            assert_eq!(*max_turns, 9);
        }
        BoundRuntime::Rho { .. }
        | BoundRuntime::Antigravity { .. }
        | BoundRuntime::Devin { .. }
        | BoundRuntime::Kiro { .. } => {
            panic!("expected Claude bound runtime")
        }
    }
}

// Covers: a plan frozen for the retired agy_acp_server runtime (its own
// argv, its own executable) refuses to resume instead of driving that binary
// with `agy acp` argv; a plan frozen for `agy acp` binds with its tools.
// Owner: frozen workflow agent binding
#[test]
fn frozen_antigravity_requires_an_agy_acp_plan() {
    let frozen = |arguments: &[&str]| rho_workflow::ResolvedAgent {
        options: Default::default(),
        agent_id: "agy".into(),
        fingerprint: "0".repeat(64),
        runtime: rho_workflow::AgentRuntime::Antigravity,
        source_origin: "project".into(),
        trust_required: false,
        plugin_trust_required: false,
        prompt_policy: "extend:frozen".into(),
        provider: None,
        model: Some("gemini-3.8-flash".into()),
        reasoning: None,
        step_limit: 9,
        capabilities: ["run_command".to_owned()].into_iter().collect(),
        permission_ceiling: "bypass".into(),
        auth_profile: None,
        fast: false,
        executable: None,
        executable_identity: None,
        arguments: arguments.iter().map(|arg| (*arg).to_owned()).collect(),
    };
    let current = Config {
        permission_mode: rho_other_agents::permission::PermissionMode::Bypass,
        ..Config::default()
    };
    assert!(AgentBinder::bind_frozen(&frozen(&["--uid="]), &current, &capabilities()).is_err());
    let bound = AgentBinder::bind_frozen(
        &frozen(rho_other_agents::antigravity_runtime::executable::SERVER_ARGS),
        &current,
        &capabilities(),
    )
    .unwrap();
    assert!(matches!(
        bound.runtime(),
        BoundRuntime::Antigravity { tools, .. }
            if tools == &[rho_other_agents::antigravity_runtime::tools::AntigravityTool::RunCommand]
    ));
}

// Covers: a plan frozen for the removed cursor runtime still loads from its
// saved graph, so it can be listed and cancelled, and binding it asks for a
// new plan instead of running anything.
// Owner: frozen workflow agent binding
#[test]
fn frozen_cursor_plan_loads_and_asks_to_plan_again() {
    let saved = serde_json::json!({
        "agent_id": "cursor-worker",
        "fingerprint": "0".repeat(64),
        "runtime": "cursor",
        "source_origin": "project",
        "trust_required": true,
        "prompt_policy": "extend:frozen",
        "provider": null,
        "model": "composer-2.5",
        "reasoning": null,
        "step_limit": 9,
        "capabilities": ["read_tool_call"],
        "permission_ceiling": "bypass",
        "auth_profile": null,
        "executable": null,
        "executable_identity": null,
        "arguments": [],
    });
    let frozen: rho_workflow::ResolvedAgent = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(frozen.runtime, rho_workflow::AgentRuntime::RetiredCursor);
    assert_eq!(serde_json::to_value(&frozen).unwrap(), saved);
    let error = AgentBinder::bind_frozen(&frozen, &Config::default(), &capabilities()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "frozen agent 'cursor-worker' was planned for the retired cursor runtime; plan the workflow again"
    );
}

// Covers: bind keeps the host web_search ceiling; registration, not bind, gates
// current readiness so interactive rebind can enable search later.
// Owner: delegated agent binding
#[test]
fn bind_keeps_web_search_ceiling_when_search_is_currently_off() {
    let mut host = Config::with_model("openai", "gpt-5.5", "api-key");
    host.web_search.mode = crate::config::WebSearchMode::Off;
    let available = capability_set(&["read_file", "web_search"]);
    let bound = AgentBinder::bind(
        definition(ToolPolicy::All),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: available,
        },
        &host,
    )
    .unwrap();
    assert!(bound
        .rho_capabilities()
        .unwrap()
        .contains(&ToolCapability::WebSearch));
}

#[test]
fn agent_model_alias_conflicting_with_pinned_provider_errors() {
    let config = Config {
        model_aliases: aliases(&[("deep", "anthropic/claude-opus-4-8")]),
        ..Config::default()
    };
    let error = AgentBinder::bind(
        definition_with_model(ModelPolicy::Select(crate::agent::ModelSelection {
            provider: Some("openai".into()),
            model: "@deep".into(),
            auth: None,
            fast: false,
        })),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &config,
    )
    .unwrap_err();

    assert!(
        error.to_string().contains(
            "model alias '@deep' resolves to provider 'anthropic', which conflicts with the agent's provider 'openai'"
        ),
        "{error:#}"
    );
}

fn definition_with_model(model: ModelPolicy) -> Arc<AgentDefinition> {
    Arc::new(AgentDefinition {
        runtime: AgentRuntimeSpec::Rho {
            tools: ToolPolicy::All,
            model,
            reasoning: None,
        },
        ..definition(ToolPolicy::All).as_ref().clone()
    })
}

fn aliases(pairs: &[(&str, &str)]) -> crate::model_aliases::ModelAliases {
    crate::model_aliases::ModelAliases::from_entries(
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    )
    .unwrap()
}

// Covers: an agent pin to a decision-model host, by provider or by auth,
// fails at bind instead of becoming a conversation provider that cannot chat.
// Owner: agent binding
#[test]
fn agent_pin_to_a_decision_model_host_is_refused() {
    let pins = [
        ("provider", Some("typesafe"), None),
        ("auth", None, Some("typesafe-api-key")),
    ];
    for (name, provider, auth) in pins {
        let error = AgentBinder::bind(
            definition_with_model(ModelPolicy::Select(crate::agent::ModelSelection {
                provider: provider.map(str::to_owned),
                model: "jev-latest".into(),
                auth: auth.map(str::to_owned),
                fast: false,
            })),
            AgentInvocation {
                role: AgentRole::InteractiveRoot,
                available_tools: capabilities(),
            },
            &Config::default(),
        )
        .unwrap_err();

        assert_eq!(
            format!("{error:#}"),
            "agent 'test': provider 'typesafe' serves decision models, not chat models",
            "{name}"
        );
    }
}

// Covers: while nobody chose a conversation model, an agent that runs on
// it fails to bind with ModelRequired, so no session goes on to build a
// provider for an empty model, and neither does one that names only its
// model; one that names its provider and model binds on them.
// Owner: agent binding
#[test]
fn only_an_agent_that_names_its_whole_model_binds_while_none_is_set_up() {
    let bind = |model: ModelPolicy| {
        AgentBinder::bind_with_credentials(
            definition_with_model(model),
            AgentInvocation {
                role: AgentRole::DaemonRoot,
                available_tools: capabilities(),
            },
            &Config::default(),
            /*model_override*/ None,
            &credentials(&["xai-oauth"]),
        )
        .map(|bound| {
            let config = bound.rho_config().unwrap();
            format!(
                "{}/{}",
                config.expect_conversation_model().provider,
                config.expect_conversation_model().model
            )
        })
        .map_err(|error| error.downcast::<crate::config::ModelRequired>().unwrap())
    };
    let pin = |provider: Option<&str>| {
        ModelPolicy::Select(ModelSelection {
            provider: provider.map(str::to_owned),
            model: "grok-4.5".into(),
            auth: None,
            fast: false,
        })
    };

    assert_eq!(
        [
            bind(ModelPolicy::Inherit),
            bind(pin(None)),
            bind(pin(Some("xai"))),
        ],
        [
            Err(crate::config::ModelRequired),
            Err(crate::config::ModelRequired),
            Ok("xai/grok-4.5".to_owned()),
        ]
    );
}

fn claude_definition(model: ModelPolicy) -> Arc<AgentDefinition> {
    let external_model = match &model {
        ModelPolicy::Inherit => None,
        ModelPolicy::Select(selection)
        | ModelPolicy::Prefer(selection)
        | ModelPolicy::Require(selection) => Some(selection.model.clone()),
    };
    Arc::new(AgentDefinition {
        id: AgentId::new("claude-test").unwrap(),
        description: "claude".into(),
        prompt: PromptPolicy::Replace("plan".into()),
        runtime: AgentRuntimeSpec::ClaudeCli(crate::agent::ClaudeAgentConfig {
            options: Default::default(),
            tools: crate::agent::ClaudeToolPolicy::Allow(vec!["Read".into(), "Bash(git *)".into()]),
            inherit_claude_config: true,
            model: external_model,
            reasoning: None,
        }),
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    })
}

#[test]
fn claude_binding_is_typed_and_does_not_resolve_aliases_or_mutate_host_config() {
    let host = Config {
        model_aliases: aliases(&[("deep", "anthropic/claude-opus-4-8")]),
        permission_mode: rho_other_agents::permission::PermissionMode::Plan,
        ..Config::with_model("openai", "gpt-5.5", "api-key")
    };
    let bound = AgentBinder::bind(
        claude_definition(ModelPolicy::Select(ModelSelection {
            provider: None,
            model: "opus".into(),
            auth: None,
            fast: false,
        })),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &host,
    )
    .unwrap();

    match bound.runtime() {
        BoundRuntime::ClaudeCli {
            model,
            tools,
            inherit_claude_config,
            permission_mode,
            max_turns,
            reasoning,
            ..
        } => {
            assert_eq!(model.as_deref(), Some("opus"));
            assert_eq!(
                tools.as_slice(),
                ["Read".to_string(), "Bash(git *)".to_string()].as_slice()
            );
            assert!(*inherit_claude_config);
            assert_eq!(
                *permission_mode,
                rho_other_agents::permission::PermissionMode::Plan
            );
            assert_eq!(*max_turns, crate::sdk_config::run_step_limit().get() as u64);
            assert!(reasoning.is_none());
        }
        BoundRuntime::Rho { .. }
        | BoundRuntime::Antigravity { .. }
        | BoundRuntime::Devin { .. }
        | BoundRuntime::Kiro { .. } => {
            panic!("expected Claude bound runtime")
        }
    }
    assert!(bound.rho_config().is_none());
    assert!(bound.rho_capabilities().is_none());
    // Host config is not mutated through binding.
    assert_eq!(host.expect_conversation_model().provider, "openai");
    assert_eq!(host.expect_conversation_model().model, "gpt-5.5");
}

// Covers: a claude-cli agent binds as a delegated child or a daemon
// session's root, whose turns the daemon runs one ACP process each, and
// never as the TUI's or `rho run`'s root, which run Rho's own loop.
// Owner: agent binding.
#[test]
fn claude_runtime_binds_only_where_rho_runs_it_over_acp() {
    let binds = |role| {
        AgentBinder::bind(
            claude_definition(ModelPolicy::Inherit),
            AgentInvocation {
                role,
                available_tools: capabilities(),
            },
            &Config::default(),
        )
        .is_ok()
    };
    pretty_assertions::assert_eq!(
        [
            AgentRole::InteractiveRoot,
            AgentRole::AutomationRoot,
            AgentRole::DaemonRoot,
            AgentRole::Delegated,
        ]
        .map(binds),
        [false, false, true, true]
    );
}

#[test]
fn claude_runtime_rejects_alias_models_at_bind() {
    // Parse rejects aliases; bind re-checks constructed configs.
    let error = AgentBinder::bind(
        claude_definition(ModelPolicy::Select(ModelSelection {
            provider: None,
            model: "@deep".into(),
            auth: None,
            fast: false,
        })),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &Config::default(),
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("does not resolve Rho model aliases"),
        "{error:#}"
    );
    assert!(error.to_string().contains("@deep"), "{error:#}");
}

#[test]
fn claude_runtime_maps_supported_reasoning_and_rejects_unmapped() {
    let mut mapped = claude_definition(ModelPolicy::Inherit).as_ref().clone();
    if let AgentRuntimeSpec::ClaudeCli(config) = &mut mapped.runtime {
        config.reasoning = Some(rho_sdk::ReasoningLevel::High);
    }
    let bound = AgentBinder::bind(
        Arc::new(mapped),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &Config::default(),
    )
    .unwrap();
    match bound.runtime() {
        BoundRuntime::ClaudeCli { reasoning, .. } => {
            assert_eq!(*reasoning, Some(rho_sdk::ReasoningLevel::High));
        }
        BoundRuntime::Rho { .. }
        | BoundRuntime::Antigravity { .. }
        | BoundRuntime::Devin { .. }
        | BoundRuntime::Kiro { .. } => {
            panic!("expected Claude bound runtime")
        }
    }

    let mut unmapped = claude_definition(ModelPolicy::Inherit).as_ref().clone();
    if let AgentRuntimeSpec::ClaudeCli(config) = &mut unmapped.runtime {
        config.reasoning = Some(rho_sdk::ReasoningLevel::Minimal);
    }
    let error = AgentBinder::bind(
        Arc::new(unmapped),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &Config::default(),
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("not a Claude Code effort level"),
        "{error:#}"
    );
}

// Covers: attach reads bound reasoning from the Starting snapshot; Claude
// inherit stays absent so the header can omit the field.
// Owner: agent bind identity
#[test]
fn artifact_identity_stamps_bound_reasoning_onto_starting_status() {
    let host = Config {
        reasoning: rho_sdk::ReasoningLevel::Low,
        ..Config::with_test_model()
    };
    let rho = AgentBinder::bind(
        definition(ToolPolicy::All),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &host,
    )
    .unwrap();
    let rho_identity = rho.artifact_identity();
    assert_eq!(rho_identity.reasoning, Some(rho_sdk::ReasoningLevel::Low));
    assert_eq!(
        rho_identity.starting_status().reasoning,
        Some(rho_sdk::ReasoningLevel::Low)
    );

    let inherit = AgentBinder::bind(
        claude_definition(ModelPolicy::Inherit),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &Config::default(),
    )
    .unwrap();
    let inherit_identity = inherit.artifact_identity();
    assert_eq!(inherit_identity.reasoning, None);
    assert_eq!(inherit_identity.starting_status().reasoning, None);

    let mut mapped = claude_definition(ModelPolicy::Inherit).as_ref().clone();
    if let AgentRuntimeSpec::ClaudeCli(config) = &mut mapped.runtime {
        config.reasoning = Some(rho_sdk::ReasoningLevel::High);
    }
    let high = AgentBinder::bind(
        Arc::new(mapped),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &Config::default(),
    )
    .unwrap();
    let high_identity = high.artifact_identity();
    assert_eq!(high_identity.reasoning, Some(rho_sdk::ReasoningLevel::High));
    assert_eq!(
        high_identity.starting_status().reasoning,
        Some(rho_sdk::ReasoningLevel::High)
    );
}

// Covers: pinning provider xai must not force API-key auth over host OAuth
// Owner: agent binding
#[test]
fn provider_without_auth_keeps_compatible_host_auth() {
    let host = Config::with_model("xai", "grok-4.5", "xai-oauth");
    let bound = AgentBinder::bind_with_credentials(
        definition_with_model(ModelPolicy::Prefer(ModelSelection {
            provider: Some("xai".into()),
            model: "grok-4.5".into(),
            auth: None,
            fast: false,
        })),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &host,
        /*model_override*/ None,
        &credentials(&["xai-api-key", "xai-oauth"]),
    )
    .unwrap();
    let config = bound.rho_config().unwrap();
    assert_eq!(config.expect_conversation_model().provider, "xai");
    assert_eq!(config.expect_conversation_model().auth, "xai-oauth");
    assert_eq!(config.expect_conversation_model().model, "grok-4.5");
}

// Covers: with both credentials, a root agent's own model is bound on the
// account its session will run on, so `fast`, which only the account serves,
// is not refused for the key; and a child on another provider than its
// parent's takes the auth the file names for it.
// Owner: agent binding
#[test]
fn a_model_without_auth_binds_on_what_its_role_runs_on() {
    let file = |auth: &str| {
        Config::parse_settings(&format!(
            "[model]\nprovider = \"xai\"\nmodel = \"grok-4.7\"\n{auth}"
        ))
        .unwrap()
    };
    let mut on_openai = file("auth = \"xai-api-key\"\n");
    on_openai.set_conversation_model(
        "openai".into(),
        "gpt-5.5".into(),
        "api-key".into(),
        crate::config::AuthOrigin::Configured,
    );
    for (host, role, fast, expected) in [
        (file(""), AgentRole::DaemonRoot, true, "xai-oauth"),
        (file(""), AgentRole::Workflow, true, "xai-oauth"),
        (on_openai, AgentRole::Delegated, false, "xai-api-key"),
    ] {
        let bound = AgentBinder::bind_with_credentials(
            definition_with_model(ModelPolicy::Prefer(ModelSelection {
                provider: Some("xai".into()),
                model: "grok-4.7".into(),
                auth: None,
                fast,
            })),
            AgentInvocation {
                role,
                available_tools: capabilities(),
            },
            &host,
            /*model_override*/ None,
            &credentials(&["xai-api-key", "xai-oauth"]),
        )
        .unwrap();
        let runs = bound.rho_config().unwrap().expect_conversation_model();
        assert_eq!(runs.auth, expected, "{role:?}");
    }
}

// Covers: explicit auth pin overrides host auth for the bound run
// Owner: agent binding
#[test]
fn explicit_auth_pin_overrides_host_auth() {
    let host = Config::with_model("xai", "grok-4.5", "xai-oauth");
    let bound = AgentBinder::bind_with_credentials(
        definition_with_model(ModelPolicy::Select(ModelSelection {
            provider: Some("xai".into()),
            model: "grok-4.5".into(),
            auth: Some("xai-api-key".into()),
            fast: false,
        })),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &host,
        /*model_override*/ None,
        &credentials(&["xai-oauth"]),
    )
    .unwrap();
    let config = bound.rho_config().unwrap();
    assert_eq!(config.expect_conversation_model().provider, "xai");
    assert_eq!(config.expect_conversation_model().auth, "xai-api-key");
}

// Covers: cross-provider delegated launches use the target provider's host login.
// Owner: agent binding
#[test]
fn provider_switch_without_auth_uses_available_host_credentials() {
    // MemoryCredentialStore isolates storage, not discovery_auth's environment lookup.
    // One sanitized child keeps local API keys from changing the table's auth choices
    // without mutating parallel tests' environment. Override rules live in rho-providers.
    let thread = std::thread::current();
    let test_name = thread.name().expect("named test thread");
    const CHILD_TEST: &str = "RHO_AGENT_BINDING_CREDENTIAL_TEST";
    if std::env::var(CHILD_TEST).as_deref() != Ok(test_name) {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", test_name, "--nocapture"]);
        for name in rho_providers::credential_env_vars() {
            command.env_remove(name);
        }
        let output = command
            .env(CHILD_TEST, test_name)
            .output()
            .expect("run isolated credential test");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    let host = Config {
        model_aliases: aliases(&[("grok", "xai/grok-4.5")]),
        ..Config::with_model("openai-codex", "gpt-5.5", "codex")
    };
    let cases: &[(&str, &[&str], &str)] = &[
        (
            "provider: xai\nmodel: grok-4.5",
            &["xai-oauth"],
            "xai-oauth",
        ),
        (
            "provider: xai\nmodel: grok-4.5",
            &["xai-api-key"],
            "xai-api-key",
        ),
        (
            "provider: xai\nmodel: grok-4.5",
            &["xai-oauth", "xai-api-key"],
            "xai-oauth",
        ),
        ("provider: xai\nmodel: grok-4.5", &[], "xai-api-key"),
        ("provider: xai\nmodel: grok-4.5", &["codex"], "xai-api-key"),
        ("model: '@grok'", &["xai-oauth"], "xai-oauth"),
        (
            "provider: xai-oauth\nmodel: grok-4.5",
            &["xai-api-key"],
            "xai-oauth",
        ),
    ];
    for (selection, available, expected_auth) in cases {
        let definition = crate::agent::parse_definition(
            std::path::Path::new("grok.md"),
            "grok",
            &format!("---\ndescription: Code reviewer\n{selection}\n---\nReview the code."),
        )
        .unwrap();
        let store = credentials(available);
        let bound = AgentBinder::bind_with_credentials(
            Arc::new(definition),
            AgentInvocation {
                role: AgentRole::Delegated,
                available_tools: capabilities(),
            },
            &host,
            /*model_override*/ None,
            &store,
        )
        .unwrap();
        let config = bound.rho_config().unwrap();
        pretty_assertions::assert_eq!(
            (
                config.expect_conversation_model().provider.as_str(),
                config.expect_conversation_model().auth.as_str(),
                config.expect_conversation_model().model.as_str()
            ),
            ("xai", *expected_auth, "grok-4.5"),
            "selection={selection}, available={available:?}",
        );
    }
}

// Covers: bound prompt identity reflects inherited, selected, aliased, and auth-pinned models.
// Owner: agent binding.
#[test]
fn bound_agent_prompt_model_reflects_model_policy() {
    use crate::model_identity::PromptModel;

    let host = Config {
        model_aliases: aliases(&[("fast", "xai/grok-4.5"), ("bare", "gpt-5.6-sol")]),
        ..Config::with_model("openai", "gpt-5.5", "api-key")
    };

    let policies = [
        (
            "inherit",
            ModelPolicy::Inherit,
            PromptModel::Rho {
                provider: "openai".into(),
                model: "gpt-5.5".into(),
            },
        ),
        (
            "model only",
            ModelPolicy::Select(ModelSelection {
                provider: None,
                model: "gpt-5.6-sol".into(),
                auth: None,
                fast: false,
            }),
            PromptModel::Rho {
                provider: "openai".into(),
                model: "gpt-5.6-sol".into(),
            },
        ),
        (
            "provider and model",
            ModelPolicy::Require(ModelSelection {
                provider: Some("xai".into()),
                model: "grok-4.5".into(),
                auth: None,
                fast: false,
            }),
            PromptModel::Rho {
                provider: "xai".into(),
                model: "grok-4.5".into(),
            },
        ),
        (
            "alias that carries a provider",
            ModelPolicy::Prefer(ModelSelection {
                provider: None,
                model: "@fast".into(),
                auth: None,
                fast: false,
            }),
            PromptModel::Rho {
                provider: "xai".into(),
                model: "grok-4.5".into(),
            },
        ),
        (
            "alias that keeps the host provider",
            ModelPolicy::Select(ModelSelection {
                provider: None,
                model: "@bare".into(),
                auth: None,
                fast: false,
            }),
            PromptModel::Rho {
                provider: "openai".into(),
                model: "gpt-5.6-sol".into(),
            },
        ),
        (
            "auth pin without provider",
            ModelPolicy::Select(ModelSelection {
                provider: None,
                model: "claude-fable-5".into(),
                auth: Some("anthropic-api-key".into()),
                fast: false,
            }),
            PromptModel::Rho {
                provider: "anthropic".into(),
                model: "claude-fable-5".into(),
            },
        ),
    ];

    for (name, policy, expected) in policies {
        let definition = definition_with_model(policy);
        let store = credentials(&["xai-oauth"]);
        let bound = AgentBinder::bind_with_credentials(
            Arc::clone(&definition),
            AgentInvocation {
                role: AgentRole::Delegated,
                available_tools: capabilities(),
            },
            &host,
            /*model_override*/ None,
            &store,
        )
        .unwrap();

        pretty_assertions::assert_eq!(bound.prompt_model().unwrap(), expected, "{name}");
    }
}

// Covers: a claude-cli agent reports its pass-through model, not a Rho one.
// Owner: agent binding.
#[test]
fn bound_claude_agent_prompt_model_is_the_pass_through_value() {
    use crate::model_identity::PromptModel;

    for model in [Some("opus".to_string()), None] {
        let definition = Arc::new(AgentDefinition {
            runtime: AgentRuntimeSpec::ClaudeCli(crate::agent::ClaudeAgentConfig {
                options: Default::default(),
                tools: crate::agent::ClaudeToolPolicy::None,
                inherit_claude_config: false,
                model: model.clone(),
                reasoning: None,
            }),
            ..definition(ToolPolicy::All).as_ref().clone()
        });

        let bound = AgentBinder::bind(
            Arc::clone(&definition),
            AgentInvocation {
                role: AgentRole::Delegated,
                available_tools: capabilities(),
            },
            &Config::default(),
        )
        .unwrap();

        pretty_assertions::assert_eq!(
            bound.prompt_model().unwrap(),
            PromptModel::ExternalCli {
                runtime: rho_other_agents::agent_runtime::AgentRuntime::ClaudeCli,
                requested: model,
                resolved: None,
            }
        );
    }
}

// Covers: a delegated agent's fast mode comes from its own definition, never
// the parent's /fast, and an unsupported pin fails bind instead of running.
// Owner: agent binding policy
#[test]
fn delegated_fast_mode_follows_definition_not_parent() {
    let pinned = |provider: &str, model: &str, auth: &str, fast: bool| {
        Arc::new(AgentDefinition {
            runtime: AgentRuntimeSpec::Rho {
                tools: ToolPolicy::All,
                model: ModelPolicy::Select(ModelSelection {
                    provider: Some(provider.into()),
                    model: model.into(),
                    auth: Some(auth.into()),
                    fast,
                }),
                reasoning: None,
            },
            ..definition(ToolPolicy::All).as_ref().clone()
        })
    };
    let inherit = definition(ToolPolicy::All);
    let store = credentials(&["codex", "xai-oauth", "xai-api-key"]);
    // (definition, parent fast_mode, expected child fast_mode or bind error)
    let cases: [(Arc<AgentDefinition>, bool, Result<bool, ()>); 6] = [
        (
            pinned("openai-codex", "gpt-5.6-sol", "codex", true),
            false,
            Ok(true),
        ),
        (
            pinned("openai-codex", "gpt-5.6-sol", "codex", false),
            true,
            Ok(false),
        ),
        (inherit.clone(), true, Ok(false)),
        (
            pinned("xai", "grok-4.7", "xai-oauth", true),
            false,
            Ok(true),
        ),
        (
            pinned("xai", "grok-4.7", "xai-api-key", true),
            false,
            Err(()),
        ),
        (
            pinned("openai-codex", "gpt-5.3-codex", "codex", true),
            true,
            Err(()),
        ),
    ];
    for (index, (definition, parent_fast, expected)) in cases.into_iter().enumerate() {
        let host = Config {
            fast_mode: parent_fast,
            ..Config::with_model("openai-codex", "gpt-5.6-sol", "codex")
        };
        let result = AgentBinder::bind_with_credentials(
            definition,
            AgentInvocation {
                role: AgentRole::Delegated,
                available_tools: capabilities(),
            },
            &host,
            /*model_override*/ None,
            &store,
        );
        let actual = result
            .map(|bound| bound.rho_config().expect("rho config").fast_mode)
            .map_err(|_| ());
        assert_eq!(actual, expected, "case {index}");
    }
}

// Covers: a model picked in `/agents` for a read-only (plugin) agent replaces
// the file's pinned model and fast flag, and its reasoning wins only when set;
// an explicit per-call selection still wins over the configured entry.
// Owner: agent binding
#[test]
fn configured_model_override_replaces_the_definition_model() {
    let pinned = Arc::new(AgentDefinition {
        runtime: AgentRuntimeSpec::Rho {
            tools: ToolPolicy::All,
            model: ModelPolicy::Select(ModelSelection {
                provider: Some("openai-codex".into()),
                model: "gpt-5.5".into(),
                auth: Some("codex".into()),
                fast: true,
            }),
            reasoning: Some(ReasoningLevel::High),
        },
        ..definition(ToolPolicy::All).as_ref().clone()
    });
    let store = credentials(&["codex", "xai-api-key"]);
    // (entry reasoning, per-call selection, expected provider/model/auth/reasoning)
    let cases = [
        (
            None,
            None,
            ("xai", "grok-4.7", "xai-api-key", ReasoningLevel::High),
        ),
        (
            Some(ReasoningLevel::Low),
            None,
            ("xai", "grok-4.7", "xai-api-key", ReasoningLevel::Low),
        ),
        (
            Some(ReasoningLevel::Low),
            Some("openai-codex/gpt-6.1-sol"),
            ("openai-codex", "gpt-6.1-sol", "codex", ReasoningLevel::Low),
        ),
    ];
    for (configured, per_call, expected) in cases {
        let mut host = Config::default();
        let mut entry = crate::config::InternalAgentModelConfig::new(
            "xai".into(),
            "grok-4.7".into(),
            "xai-api-key".into(),
        );
        entry.reasoning = configured;
        host.set_internal_agent_model_config("test", entry);
        let bound = AgentBinder::bind_with_credentials(
            pinned.clone(),
            AgentInvocation {
                role: AgentRole::Delegated,
                available_tools: capabilities(),
            },
            &host,
            per_call.map(ModelOverride::Reference),
            &store,
        )
        .expect("bind");
        let config = bound.rho_config().expect("rho config");
        assert_eq!(
            (
                config.expect_conversation_model().provider.as_str(),
                config.expect_conversation_model().model.as_str(),
                config.expect_conversation_model().auth.as_str(),
                config.fast_mode,
                config.reasoning,
            ),
            (expected.0, expected.1, expected.2, false, expected.3),
            "{configured:?} {per_call:?}"
        );
    }
}

// Covers: an entry that names no auth moves its agent to another provider's
// account, such as from an OpenAI key to the conversation's ChatGPT login or
// back, or off the auth it has always had while that one has credentials.
// Goes over every built-in provider and every auth a conversation can have.
// Owner: agent binding
#[test]
fn a_configured_agent_stays_on_the_provider_its_entry_names() {
    use rho_providers::{
        credentials::CredentialStore,
        provider::{builtin_providers, ProviderAuthKind},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    // Not `providers()`, which adds the custom hosts another test has active.
    let chat = || {
        builtin_providers()
            .iter()
            .filter(|provider| provider.serves_chat())
    };
    let mut moved = Vec::new();
    for entry in chat() {
        // Whoever has the entry has what its default auth needs.
        let default = entry.default_auth();
        let store = credentials(&["codex"]);
        if let ProviderAuthKind::ApiKey { account, .. } = default.auth_kind {
            store.set_secret(account, "test-api-key").unwrap();
        }
        for host in chat() {
            let chosen = host.auth_modes().map(|mode| Some(mode.id));
            for auth in chosen.chain([None]) {
                let line = auth.map_or(String::new(), |auth| format!("auth = \"{auth}\"\n"));
                std::fs::write(
                    &path,
                    format!(
                        "[model]\nprovider = \"{}\"\nmodel = \"m\"\n{line}\n[internal_agents.test]\nprovider = \"{}\"\nmodel = \"n\"\n",
                        host.name, entry.name
                    ),
                )
                .unwrap();
                let bound = AgentBinder::bind_with_credentials(
                    definition(ToolPolicy::All),
                    AgentInvocation {
                        role: AgentRole::Delegated,
                        available_tools: capabilities(),
                    },
                    &Config::load(Some(path.clone())).unwrap(),
                    /*model_override*/ None,
                    &store,
                )
                .unwrap();
                let runs = bound.rho_config().unwrap().expect_conversation_model();
                let expected = auth
                    .filter(|_| host.name == entry.name)
                    .unwrap_or(default.id);
                if (runs.provider.as_str(), runs.auth.as_str()) != (entry.name, expected) {
                    moved.push(format!(
                        "{} beside {} {auth:?} ran on {} {}, not {expected}",
                        entry.name, host.name, runs.provider, runs.auth
                    ));
                }
            }
        }
    }
    assert_eq!(moved, Vec::<String>::new());
}

// Covers: a configured agent whose entry names no auth asks for the
// provider's default when only another of its auths has credentials, or
// bills an API key beside an account someone signed in to.
// Owner: agent binding
#[test]
fn a_configured_agent_uses_the_sign_in_that_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    for (provider, signed_in, runs_on) in [
        // The AWS CLI holds that login, so the store holds nothing.
        ("aws-bedrock", &[][..], "aws-login"),
        ("xai", &["xai-oauth"], "xai-oauth"),
        ("xai", &["xai-api-key", "xai-oauth"], "xai-oauth"),
    ] {
        std::fs::write(
            &path,
            format!(
                "[model]\nprovider = \"openai\"\nmodel = \"m\"\n\n[internal_agents.test]\nprovider = \"{provider}\"\nmodel = \"grok-4.7\"\n"
            ),
        )
        .unwrap();
        let bound = AgentBinder::bind_with_credentials(
            definition(ToolPolicy::All),
            AgentInvocation {
                role: AgentRole::Delegated,
                available_tools: capabilities(),
            },
            &Config::load(Some(path.clone())).unwrap(),
            /*model_override*/ None,
            &credentials(signed_in),
        )
        .unwrap();
        let runs = bound.rho_config().unwrap().expect_conversation_model();
        assert_eq!(
            (runs.provider.as_str(), runs.auth.as_str()),
            (provider, runs_on)
        );
    }
}

// Covers: an override that would switch runtime fails at bind instead of
// being ignored, for both a Claude Code entry and a non-Rho definition.
// Owner: agent binding
#[test]
fn configured_model_override_refuses_a_runtime_switch() {
    use crate::agent::configured_model::ConfiguredModelError;
    let rho = definition(ToolPolicy::All);
    let claude = claude_definition(ModelPolicy::Inherit);
    let cases = [
        (
            rho.clone(),
            crate::config::InternalAgentModelConfig::claude_cli(None),
            ConfiguredModelError::ClaudeCodeTarget { id: rho.id.clone() },
        ),
        (
            claude.clone(),
            crate::config::InternalAgentModelConfig::new(
                "xai".into(),
                "grok-4.7".into(),
                "xai-api-key".into(),
            ),
            ConfiguredModelError::ExternalRuntime {
                id: claude.id.clone(),
                runtime: claude.runtime.runtime().to_string(),
            },
        ),
    ];
    for (agent, entry, expected) in cases {
        let mut host = Config::default();
        host.set_internal_agent_model_config(agent.id.as_str(), entry);
        let result = AgentBinder::bind_with_credentials(
            agent.clone(),
            AgentInvocation {
                role: AgentRole::Delegated,
                available_tools: capabilities(),
            },
            &host,
            /*model_override*/ None,
            &credentials(&["xai-api-key"]),
        );
        let error = result.expect_err("bound with a runtime switch");
        assert_eq!(
            error.downcast_ref::<ConfiguredModelError>(),
            Some(&expected)
        );
    }
}

// Covers: a stray `[internal_agents.<built-in id>]` entry must not change a
// built-in agent's model; only plugin-style catalog agents take overrides.
// Owner: agent binding
#[test]
fn configured_model_override_skips_built_in_agents() {
    let explorer = Arc::new(AgentDefinition {
        id: AgentId::new("explorer").unwrap(),
        ..definition_with_model(ModelPolicy::Select(ModelSelection {
            provider: Some("openai-codex".into()),
            model: "gpt-5.5".into(),
            auth: Some("codex".into()),
            fast: false,
        }))
        .as_ref()
        .clone()
    });
    let mut host = Config::default();
    host.set_internal_agent_model_config(
        "explorer",
        crate::config::InternalAgentModelConfig::new(
            "xai".into(),
            "grok-4.7".into(),
            "xai-api-key".into(),
        ),
    );
    let bound = AgentBinder::bind_with_credentials(
        explorer,
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: capabilities(),
        },
        &host,
        /*model_override*/ None,
        &credentials(&["codex", "xai-api-key"]),
    )
    .expect("bind");
    let config = bound.rho_config().expect("rho config");
    assert_eq!(
        (
            config.expect_conversation_model().provider.as_str(),
            config.expect_conversation_model().model.as_str()
        ),
        ("openai-codex", "gpt-5.5")
    );
}

// Covers: an agent that reports to its starter binds only as a session's
// root, since a delegated run or a workflow node has no turns of its own to
// be woken for; the `agent` tool can name one it was never offered.
// Owner: agent binding by role.
#[test]
fn an_agent_that_reports_to_its_starter_binds_only_as_a_root() {
    let reporter = Arc::new(AgentDefinition {
        starter_hears: crate::agent::StarterHears::Reports,
        ..(*definition(ToolPolicy::All)).clone()
    });
    let binds = |role| {
        AgentBinder::bind(
            Arc::clone(&reporter),
            AgentInvocation {
                role,
                available_tools: capabilities(),
            },
            &Config::with_test_model(),
        )
        .is_ok()
    };

    assert_eq!(
        [
            AgentRole::InteractiveRoot,
            AgentRole::DaemonRoot,
            AgentRole::AutomationRoot,
            AgentRole::Delegated,
            AgentRole::Workflow,
        ]
        .map(binds),
        [true, true, true, false, false]
    );
}

// Covers: a run that starts Devin's session carries its instructions ahead
// of whatever preamble it already had (a handoff's summary), while a
// resumed run, or one with no instructions, leaves the preamble alone.
// Owner: Devin's system-prompt stand-in; daemon sessions refreshing changed
// instructions are covered in `acp_instructions`.
#[test]
fn only_a_new_devin_session_carries_the_instructions() {
    let instructions = PromptPolicy::Extend("Work on your own VM.\n".into());
    let cases = [
        (
            "new, no preamble",
            &instructions,
            None,
            None,
            Some("<rho_instructions>\nWork on your own VM.\n</rho_instructions>"),
        ),
        (
            "new, after a summary",
            &instructions,
            None,
            Some("summary"),
            Some("<rho_instructions>\nWork on your own VM.\n</rho_instructions>\n\nsummary"),
        ),
        (
            "resumed",
            &instructions,
            Some("devin-session"),
            Some("updated"),
            Some("updated"),
        ),
        (
            "no instructions",
            &PromptPolicy::Extend("  ".into()),
            None,
            None,
            None,
        ),
    ];
    for (case, instructions, resume, preamble, expected) in cases {
        let mut overrides = rho_other_agents::cli_runtime::CliSessionOverrides {
            resume: resume.map(str::to_owned),
            preamble: preamble.map(str::to_owned),
            ..Default::default()
        };
        cli_sessions::instruct_new_devin_session(instructions, &mut overrides);
        assert_eq!(overrides.preamble.as_deref(), expected, "{case}");
    }
}

// Covers: where a run the `agent` tool starts binds to, and on which model,
// by the session that starts it: a session on Claude Code or Antigravity
// runs rho's agents there, on its own model, and names what each goes
// without; one that names a model or another runtime runs as defined; and
// one the session's runtime can't run fails, saying why. Kills: a run that
// quietly takes another model, or loses a tool it lists unsaid.
// Owner: agent binding (delegated runs).
#[test]
fn a_child_runs_where_its_session_does_or_fails() {
    use rho_other_agents::permission::PermissionMode::{
        self, AllowEdits, Auto, Bypass, Plan, Supervised,
    };
    use Attendance::{Attended, Unattended};

    let agent = |prompt, tools: &[&str], model, reasoning| {
        Arc::new(AgentDefinition {
            prompt,
            runtime: AgentRuntimeSpec::Rho {
                tools: ToolPolicy::Allow(
                    tools
                        .iter()
                        .map(|name| ToolCapability::parse((*name).to_owned()))
                        .collect(),
                ),
                model,
                reasoning,
            },
            ..(*definition(ToolPolicy::All)).clone()
        })
    };
    let adds = || PromptPolicy::Extend("Do it.".into());
    let selected = |provider: Option<&str>, model: &str| {
        ModelPolicy::Select(ModelSelection {
            provider: provider.map(str::to_owned),
            model: model.into(),
            auth: provider.map(|_| "api-key".into()),
            fast: false,
        })
    };
    let inherit = || ModelPolicy::Inherit;
    let shell = agent(adds(), &["shell", "agent"], inherit(), None);
    let reader = agent(
        adds(),
        &["read_file", "grep"],
        inherit(),
        Some(ReasoningLevel::Low),
    );
    let searcher = agent(
        adds(),
        &["read_file", "web_search"],
        inherit(),
        Some(ReasoningLevel::Minimal),
    );
    let served_alone = agent(adds(), &["grep"], inherit(), None);
    let replaces = agent(
        PromptPolicy::Replace("Only this.".into()),
        &["read_file"],
        inherit(),
        None,
    );
    let pinned = agent(
        adds(),
        &["read_file"],
        selected(Some("openai"), "gpt-5.5"),
        None,
    );
    let claudes = claude_definition(ModelPolicy::Inherit);
    let on_haiku = claude_definition(selected(None, "haiku"));
    let sessions_model = ExternalModel {
        model: Some("the-sessions".into()),
        effort: Some(ReasoningLevel::High),
    };

    let rho = AgentRuntime::Rho;
    let (claude, agy) = (AgentRuntime::ClaudeCli, AgentRuntime::Antigravity);
    let sessions = Some("the-sessions");
    let on_rho = || Ok((rho, Some("gpt-5.5"), vec![]));
    let runs = |runtime, without: &[&'static str]| Ok((runtime, sessions, without.to_vec()));
    let refused = |why| {
        Err(format!(
            "`test` can't run on {why}; name a `model` to run it on Rho"
        ))
    };
    type Expected = Result<(AgentRuntime, Option<&'static str>, Vec<&'static str>), String>;
    let cases: [(&Arc<AgentDefinition>, _, PermissionMode, _, Expected); 21] = [
        (&shell, rho, Auto, Attended, on_rho()),
        (&claudes, rho, Plan, Attended, Ok((claude, None, vec![]))),
        (&shell, claude, Auto, Attended, runs(claude, &[])),
        (&reader, claude, AllowEdits, Attended, runs(claude, &[])),
        (
            &searcher,
            claude,
            Plan,
            Attended,
            runs(claude, &["reasoning level `minimal`"]),
        ),
        (
            &shell,
            claude,
            Supervised,
            Unattended,
            refused("Claude Code in Supervised: nobody can answer its approvals"),
        ),
        (
            &shell,
            claude,
            AllowEdits,
            Attended,
            refused(
                "Claude Code in Allow edits: its tools include some that mode would have to ask about",
            ),
        ),
        (
            &replaces,
            claude,
            Auto,
            Attended,
            refused("Claude Code: it replaces rho's prompt instead of adding to it"),
        ),
        (&pinned, claude, Auto, Attended, on_rho()),
        (&claudes, claude, Plan, Attended, runs(claude, &[])),
        (
            &on_haiku,
            claude,
            Plan,
            Attended,
            Ok((claude, Some("haiku"), vec![])),
        ),
        (&shell, agy, Bypass, Attended, runs(agy, &[])),
        (&shell, agy, Plan, Attended, refused("Antigravity in Plan: it lists no tool that reads a file there")),
        (
            &reader,
            agy,
            Plan,
            Attended,
            runs(agy, &["reasoning level `low`"]),
        ),
        (
            &searcher,
            agy,
            Bypass,
            Attended,
            runs(agy, &["reasoning level `minimal`"]),
        ),
        (
            &searcher,
            agy,
            Plan,
            Attended,
            runs(
                agy,
                &["`web_search`", "reasoning level `minimal`"],
            ),
        ),
        (
            &served_alone,
            agy,
            Bypass,
            Attended,
            refused("Antigravity in Bypass: that runtime has none of the tools it lists"),
        ),
        (&pinned, agy, Bypass, Attended, on_rho()),
        (&claudes, agy, Bypass, Attended, Ok((claude, None, vec![]))),
        (
            &reader,
            AgentRuntime::Kiro,
            Bypass,
            Attended,
            refused("Kiro: rho can't run its own agents there yet"),
        ),
        (&pinned, AgentRuntime::Kiro, Bypass, Attended, on_rho()),
    ];
    let store = credentials(&["openai"]);
    for (index, (definition, session, permission_mode, attendance, expected)) in
        cases.into_iter().enumerate()
    {
        let mut config = Config {
            permission_mode,
            ..Config::default()
        };
        config.run_conversation_on("openai".into(), "gpt-5.5".into(), "api-key".into());
        let bound = AgentBinder::bind_child(
            Arc::clone(definition),
            Starter {
                runtime: session,
                attendance,
                external_model: &sessions_model,
            },
            &config,
            &store,
        );
        let bound = bound
            .map(|child| {
                let identity = child.bound.artifact_identity();
                (identity.runtime, identity.model, child.goes_without)
            })
            .map_err(|error| error.to_string());
        let expected = expected.map(|(runtime, model, without)| {
            let without: Vec<_> = without.into_iter().map(str::to_owned).collect();
            (runtime, model.map(str::to_owned), without)
        });
        assert_eq!(
            bound, expected,
            "case {index}: a {session:?} session in {permission_mode:?}"
        );
    }
}

// Covers: the runs a Claude Code session starts take the model its adapter
// says it runs on, `default` included, over the one it was set to, unless
// the adapter only says `default` for a model it was set to; the effort is
// the one set; and a new turn forgets what the last one's adapter said.
// Owner: agent binding (what a Claude Code session runs on).
#[test]
fn a_claude_sessions_model_is_the_one_its_adapter_reports() {
    let set_to = |model: Option<&str>| ExternalModel {
        model: model.map(str::to_owned),
        effort: Some(ReasoningLevel::High),
    };
    for (set, reported, expected) in [
        (None, None, None),
        (None, Some("default"), Some("default")),
        (None, Some("haiku"), Some("haiku")),
        (Some("opus"), None, Some("opus")),
        (Some("opus"), Some("sonnet"), Some("sonnet")),
        (Some("claude-old"), Some("default"), Some("claude-old")),
    ] {
        let running = RunningModel::default();
        running.starts_on(set_to(set));
        if let Some(reported) = reported {
            running.reported(reported);
        }
        assert_eq!(running.now(), set_to(expected), "{set:?} {reported:?}");
        running.starts_on(set_to(set));
        assert_eq!(running.now(), set_to(set), "the next turn");
    }
}
