//! Provider-boundary coverage of live app advertisement and script routing.

use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{
        ContentBlock, Message, ModelIdentity, ModelResponse, ToolCall, ToolResultStatus, ToolSpec,
    },
    provider::{ScriptedProvider, ScriptedTurn},
    tool::{ScriptedTool, ScriptedToolOutcome, ToolOutput},
    SessionOptions, SystemPrompt, Workspace,
};
use serde_json::json;

use super::{build_runtime_with_max_steps, RuntimeBuildOptions};
use crate::{
    app::policy::AppPolicy,
    compaction::CompactionConfig,
    config::{CodemodeMode, Config},
    diagnostics::RuntimeDiagnostics,
    tools::{
        code_mode::{ContextExposure, CODEMODE_TOOL_NAME, TOOL_SEARCH_NAME},
        sdk_registry::{AppToolSet, ToolBundle, ToolSetOptions},
    },
};
use rho_other_agents::permission::PermissionMode;

/// Tools whose owner chose how they reach model context, whatever their
/// names.
struct OwnedBundle(ContextExposure, Vec<Arc<dyn rho_sdk::tool::Tool>>);

impl ToolBundle for OwnedBundle {
    fn tools(&self) -> &[Arc<dyn rho_sdk::tool::Tool>] {
        &self.1
    }

    fn context_exposure(&self) -> ContextExposure {
        self.0
    }
}

fn scripted(name: &str) -> Arc<dyn rho_sdk::tool::Tool> {
    Arc::new(ScriptedTool::new(
        ToolSpec {
            name: name.into(),
            description: "documentation".into(),
            input_schema: json!({"type": "object"}),
        },
        ScriptedToolOutcome::Success(ToolOutput::text("docs")),
    ))
}

fn runtime_for(
    config: &Config,
    tools: &AppToolSet,
    provider: &ScriptedProvider,
    workspace: Workspace,
) -> rho_sdk::Rho {
    build_runtime_with_max_steps(
        RuntimeBuildOptions {
            provider: Arc::new(provider.clone()),
            tools,
            workspace,
            workspace_policy: AppPolicy::for_mode(
                PermissionMode::Bypass,
                Default::default(),
                /*search_path*/ None,
                /*channel*/ None,
            ),
            approval_session: None,
            system_prompt: SystemPrompt::None,
            reasoning: rho_sdk::ReasoningLevel::Off,
            service_tier: None,
            provider_max_retries: rho_sdk::DEFAULT_PROVIDER_MAX_RETRIES,
            compaction: CompactionConfig::from(config),
            context_window: None,
            usage_purpose: "agent",
            usage_parent_session_id: None,
            usage_recording: Default::default(),
            hook_host_labels: rho_sdk::hooks::HookHostLabels::new(),
            hooks: None,
            diagnostics: crate::diagnostics::test_diagnostics("test", "test"),
            recall: None,
            next_prompt: Default::default(),
            model_requests: None,
        },
        /*max_steps*/ None,
    )
    .unwrap()
}

fn text_turn() -> ScriptedTurn {
    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
        "done".into(),
    )]))
}

fn tool_call(id: &str, name: &str, arguments: serde_json::Value) -> ScriptedTurn {
    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
        ToolCall::new(id.into(), name.into(), arguments),
    )]))
}

// Covers: modes and descriptions are resolved for every request of ONE live
// runtime; changing mode must neither rebuild it nor leak unsearched schemas of
// a bundle its owner hid from context, and keeps one its owner keeps in
// every mode, whatever the tools' names.
// Owner: app runtime builder + SDK visibility snapshot.
#[tokio::test]
async fn codemode_mode_selects_each_live_provider_request() {
    use CodemodeMode::{On, Only};
    let config = Config::default();
    let mut tools = AppToolSet::new(
        crate::tools::sdk_registry::test_host(),
        &config,
        RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled),
        ToolSetOptions::default(),
    );
    tools.add_bundle(OwnedBundle(
        ContextExposure::Hidden,
        vec![scripted("openapi__docs__lookup")],
    ));
    tools.add_bundle(OwnedBundle(ContextExposure::Kept, vec![scripted("ui")]));
    let provider = ScriptedProvider::new(
        ModelIdentity::new("test", "test", "test"),
        [text_turn(), text_turn(), text_turn()],
    );
    let runtime = runtime_for(
        &config,
        &tools,
        &provider,
        Workspace::new(std::env::current_dir().unwrap()).unwrap(),
    );
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let watched = [
        CODEMODE_TOOL_NAME,
        TOOL_SEARCH_NAME,
        "read_file",
        "write",
        "openapi__docs__lookup",
        "ui",
    ];
    let cases = [
        (On, [true, true, true, true, false, true]),
        (Only, [true, true, false, false, false, true]),
        (On, [true, true, true, true, false, true]),
    ];
    for (index, (mode, expected)) in cases.into_iter().enumerate() {
        tools.code_mode().set_mode(mode);
        session.complete("hi").await.unwrap();
        let requests = provider.recorded_requests();
        let declared = &requests[index].tools;
        assert_eq!(
            watched.map(|name| declared.iter().any(|spec| spec.name == name)),
            expected
        );
        if mode == On {
            let original = tools
                .tools()
                .iter()
                .find(|tool| tool.spec().name == "read_file")
                .unwrap()
                .spec();
            assert_eq!(
                declared
                    .iter()
                    .find(|spec| spec.name == "read_file")
                    .unwrap(),
                &original
            );
        }
        let original = tools
            .tools()
            .iter()
            .find(|tool| tool.spec().name == CODEMODE_TOOL_NAME)
            .unwrap()
            .spec();
        assert_eq!(
            declared
                .iter()
                .find(|spec| spec.name == CODEMODE_TOOL_NAME)
                .unwrap(),
            &original
        );
    }
}

// Covers: a message of the bot's chat that a script sent, which no client
// would show
// Owner: application runtime tool exposure.
#[tokio::test]
async fn no_script_calls_a_tool_that_stands_alone() {
    let config = Config::default();
    let mut tools = AppToolSet::new(
        crate::tools::sdk_registry::test_host(),
        &config,
        RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled),
        ToolSetOptions::default(),
    );
    tools.code_mode().set_mode(CodemodeMode::Only);
    tools.add_bundle(OwnedBundle(ContextExposure::Alone, vec![scripted("say")]));
    let script = json!({"script": r#"result = call_tool("say", {})["content"]"#});
    let provider = ScriptedProvider::new(
        ModelIdentity::new("test", "test", "test"),
        [
            tool_call("nested", CODEMODE_TOOL_NAME, script),
            tool_call("direct", "say", json!({})),
            text_turn(),
        ],
    );
    let workspace = Workspace::new(std::env::current_dir().unwrap()).unwrap();
    let runtime = runtime_for(&config, &tools, &provider, workspace);
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    session.complete("hi").await.unwrap();
    let last = provider.recorded_requests().pop().unwrap();
    let results: Vec<_> = last
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult(result) => Some(result.status),
            _ => None,
        })
        .collect();
    assert_eq!(
        results,
        [ToolResultStatus::Failed, ToolResultStatus::Succeeded]
    );
}

// Covers: only mode blocks direct model execution of unadvertised natives but
// still permits nested calls under the same session authorization.
// Owner: application runtime tool exposure.
#[tokio::test]
async fn only_mode_routes_natives_through_codemode() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let tools = AppToolSet::new(
        crate::tools::sdk_registry::test_host(),
        &config,
        RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled),
        ToolSetOptions::default(),
    );
    tools.code_mode().set_mode(CodemodeMode::Only);
    let provider = ScriptedProvider::new(
        ModelIdentity::new("test", "test", "test"),
        [
            tool_call(
                "direct",
                "write",
                json!({"path": "direct.txt", "content": "direct"}),
            ),
            tool_call(
                "nested",
                CODEMODE_TOOL_NAME,
                json!({"script": r#"result = call_tool("write", {"path": "nested.txt", "content": "nested"})["content"]"#}),
            ),
            text_turn(),
        ],
    );
    let runtime = runtime_for(
        &config,
        &tools,
        &provider,
        Workspace::new(root.path()).unwrap(),
    );
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    session.complete("write files").await.unwrap();
    assert_eq!(
        (
            root.path().join("direct.txt").exists(),
            std::fs::read_to_string(root.path().join("nested.txt")).ok()
        ),
        (false, Some("nested".into()))
    );
}

// Covers: hidden tools stay script-only: top-level search returns a hit's
// full schema but never declares it, so every request carries the same tools
// list (the provider's prompt cache starts there), a direct call fails before
// and after the search, and a script calls the tool.
// Owner: app discovery + provider advertisement + SDK dispatch.
#[tokio::test]
async fn tool_search_returns_schemas_without_declaring_hits() {
    use crate::tools::mcp::exported_name::namespaced_tool_name;

    for mode in [CodemodeMode::On, CodemodeMode::Only] {
        let config = Config::default();
        let mut tools = AppToolSet::new(
            crate::tools::sdk_registry::test_host(),
            &config,
            RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled),
            ToolSetOptions::default(),
        );
        tools.code_mode().set_mode(mode);
        let found = namespaced_tool_name("t3-code", "unwatch_pull_request");
        let parameters = json!({
            "type": "object",
            "properties": {"threadId": {"type": "string"}},
            "required": ["threadId"],
            "additionalProperties": false,
        });
        tools.add_bundle(OwnedBundle(
            ContextExposure::Hidden,
            vec![Arc::new(ScriptedTool::new(
                ToolSpec {
                    name: found.clone(),
                    description: "fixture t3-code MCP tool".into(),
                    input_schema: parameters.clone(),
                },
                ScriptedToolOutcome::Success(ToolOutput::text("called")),
            ))],
        ));
        let provider = ScriptedProvider::new(
            ModelIdentity::new("test", "test", "test"),
            [
                tool_call("before_search", &found, json!({"threadId": "thread"})),
                tool_call(
                    "search",
                    TOOL_SEARCH_NAME,
                    json!({"query": "t3-code unwatch_pull_request", "limit": 1}),
                ),
                tool_call("after_search", &found, json!({"threadId": "thread"})),
                tool_call(
                    "nested",
                    CODEMODE_TOOL_NAME,
                    json!({"script": format!(r#"result = call_tool("{found}", {{"threadId": "thread"}})["content"]"#)}),
                ),
                text_turn(),
            ],
        );
        let runtime = runtime_for(
            &config,
            &tools,
            &provider,
            Workspace::new(std::env::current_dir().unwrap()).unwrap(),
        );
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        session.complete("stop watching").await.unwrap();

        let results: Vec<_> = session
            .history()
            .into_iter()
            .filter_map(|message| match message {
                Message::ToolResult(result) => Some(result),
                _ => None,
            })
            .collect();
        assert_eq!(
            results
                .iter()
                .map(|result| (result.id.as_str(), !result.is_failure()))
                .collect::<Vec<_>>(),
            vec![
                ("before_search", false),
                ("search", true),
                ("after_search", false),
                ("nested", true),
            ],
            "mode: {mode:?}"
        );
        let search = &results[1].content;
        let hits: serde_json::Value =
            serde_json::from_str(search.split_once('\n').unwrap().1).unwrap();
        assert_eq!(
            hits,
            json!([{"name": found, "description": "fixture t3-code MCP tool", "parameters": parameters}]),
            "mode: {mode:?}"
        );
        let requests = provider.recorded_requests();
        assert!(
            requests
                .iter()
                .all(|request| request.tools == requests[0].tools),
            "mode: {mode:?}"
        );
        assert!(
            !requests[0].tools.iter().any(|spec| spec.name == found),
            "mode: {mode:?}"
        );
    }
}
