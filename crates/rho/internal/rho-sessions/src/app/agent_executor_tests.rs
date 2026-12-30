use std::sync::Arc;

use super::*;
use crate::app::subagent_host_input::SubagentHostInputBridge;

// Covers: a cancelled follow-up must not let another replace a still-written result.
// Owner: native delegated executor, which starts each generation on the same path.
#[tokio::test]
async fn follow_up_waits_for_previous_writers_even_across_cancellation() {
    let root = tempfile::tempdir().unwrap();
    let executor = AgentExecutor::new(
        crate::tools::sdk_registry::test_host(),
        Config::with_model("openai-codex", "gpt-parent", "codex"),
        root.path().join("config.toml"),
        root.path().to_owned(),
        AgentConcurrency::from_config(Some(std::num::NonZeroUsize::MIN)),
        SubagentHostInputBridge::new(),
        SubagentNoticeBridge::new(),
    );
    let agent = crate::agent::builtin_definition("default").unwrap();
    let binding = executor.bind_delegated(Arc::new(agent), None).unwrap();
    let output = root.path().join("result.json");
    let old = RunStatus {
        state: RunState::Ok,
        ..Default::default()
    };
    subagent::initialize_status(&output, &old).unwrap();
    let (writer, previous) = tokio::sync::watch::channel(old);
    let session = rho_sdk::SessionId::new();
    let follow = |previous| {
        executor
            .spawn(AgentLaunchRequest {
                binding: binding.clone(),
                run_id: "abc123".into(),
                parent_session_id: rho_sdk::SessionId::new(),
                parent_workspace: None,
                persistence: SessionPersistence::Saved,
                prompt: "continue".into(),
                output_file: output.clone(),
                events: None,
                runtime_children: None,
                workspace: LaunchWorkspace::Executor,
                conversation: ChildConversation::FollowUp {
                    session: session.clone(),
                    previous,
                },
            })
            .unwrap()
    };
    let mut first = follow(previous);
    first.cancel();
    assert_eq!(first.wait().await.state, RunState::Stopped);
    assert_eq!(subagent::read_status(&output).unwrap().state, RunState::Ok);
    let mut next = follow(first.artifact_writer());
    assert_eq!(
        next.status().last_activity.as_deref(),
        Some("waiting for the previous turn to finish saving")
    );
    let other = executor
        .concurrency
        .join(crate::app::agent_binding::CapacityClass::Rho);
    assert!(
        other.watch().place().is_none(),
        "the only slot must be free"
    );
    drop(other);
    assert_eq!(subagent::read_status(&output).unwrap().state, RunState::Ok);
    writer.send_modify(|status| status.title = Some("late title".into()));
    drop(writer);
    // No saved session at this id: opening it fails before any model call.
    assert_eq!(next.wait().await.state, RunState::Error);
    assert_eq!(next.status().title.as_deref(), Some("late title"));
    assert_eq!(
        subagent::read_status(&output).unwrap().state,
        RunState::Error
    );
}

#[test]
fn parent_selection_updates_are_shared_with_executor_clones() {
    let executor = AgentExecutor::new(
        crate::tools::sdk_registry::test_host(),
        Config::default(),
        PathBuf::new(),
        PathBuf::new(),
        crate::app::agent_concurrency::AgentConcurrency::from_config(Some(
            std::num::NonZeroUsize::MIN,
        )),
        SubagentHostInputBridge::new(),
        crate::app::subagent_messaging::SubagentNoticeBridge::new(),
    );
    let cloned = executor.clone();

    executor.update_selection(
        ConversationModel::new(
            "openai-codex",
            "gpt-5.6-luna",
            "codex",
            AuthOrigin::Inferred,
        ),
        rho_sdk::ReasoningLevel::Low,
    );
    let config = cloned.config.read().expect("delegated config lock");
    let chosen = config.expect_conversation_model();
    assert_eq!(
        (&*chosen.provider, &*chosen.model, &*chosen.auth),
        ("openai-codex", "gpt-5.6-luna", "codex")
    );
    assert_eq!(config.reasoning, rho_sdk::ReasoningLevel::Low);
    drop(config);

    executor.update_permission_mode(rho_other_agents::permission::PermissionMode::Plan);
    assert_eq!(
        cloned.launch_permission_mode(),
        rho_other_agents::permission::PermissionMode::Plan
    );
    cloned.update_permission_mode(rho_other_agents::permission::PermissionMode::Supervised);
    assert_eq!(
        executor.launch_permission_mode(),
        rho_other_agents::permission::PermissionMode::Supervised
    );
}

// Covers: an agent moves its parent's account though someone chose it, or
// stays on one nobody did where its model needs a key.
// Owner: agent executor (the parent's selection).
#[test]
fn a_parent_that_stays_on_its_auth_keeps_who_chose_it() {
    let (chosen, inferred) = (AuthOrigin::Configured, AuthOrigin::Inferred);
    let on = |model: &str, auth: &str, origin| ConversationModel::new("xai", model, auth, origin);
    for (case, before, to, expected) in [
        ("renewed", inferred, on("a", "xai-oauth", chosen), inferred),
        (
            "another model",
            chosen,
            on("b", "xai-oauth", inferred),
            chosen,
        ),
        (
            "chosen anew",
            inferred,
            on("b", "xai-oauth", chosen),
            chosen,
        ),
        (
            "another auth",
            chosen,
            on("a", "xai-api-key", inferred),
            inferred,
        ),
    ] {
        let config = Config {
            conversation_model: Some(on("a", "xai-oauth", before)),
            ..Config::default()
        };
        let executor = AgentExecutor::new(
            crate::tools::sdk_registry::test_host(),
            config,
            PathBuf::new(),
            PathBuf::new(),
            crate::app::agent_concurrency::AgentConcurrency::from_config(Some(
                std::num::NonZeroUsize::MIN,
            )),
            SubagentHostInputBridge::new(),
            crate::app::subagent_messaging::SubagentNoticeBridge::new(),
        );

        executor.update_selection(to.clone(), rho_sdk::ReasoningLevel::Low);

        let config = executor.config.read().expect("delegated config lock");
        assert_eq!(
            config.conversation_model,
            Some(ConversationModel {
                auth_origin: expected,
                ..to
            }),
            "{case}"
        );
    }
}

#[test]
fn update_selection_does_not_alter_bound_claude_runtime() {
    use crate::agent::{AgentDefinition, AgentId, AgentRuntimeSpec};
    use crate::app::agent_binding::{AgentBinder, AgentInvocation, AgentRole, BoundRuntime};
    use rho_other_agents::prompt_policy::PromptPolicy;

    let executor = AgentExecutor::new(
        crate::tools::sdk_registry::test_host(),
        Config {
            permission_mode: rho_other_agents::permission::PermissionMode::Plan,
            ..Config::with_model("openai-codex", "gpt-parent-before", "codex")
        },
        PathBuf::new(),
        PathBuf::new(),
        crate::app::agent_concurrency::AgentConcurrency::from_config(Some(
            std::num::NonZeroUsize::MIN,
        )),
        SubagentHostInputBridge::new(),
        crate::app::subagent_messaging::SubagentNoticeBridge::new(),
    );

    let definition = Arc::new(AgentDefinition {
        id: AgentId::new("claude-bound").unwrap(),
        description: "claude".into(),
        prompt: PromptPolicy::Replace("plan".into()),
        runtime: AgentRuntimeSpec::ClaudeCli(crate::agent::ClaudeAgentConfig {
            options: Default::default(),
            tools: crate::agent::ClaudeToolPolicy::Allow(vec!["Read".into()]),
            inherit_claude_config: false,
            model: Some("opus".into()),
            reasoning: None,
        }),
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    });

    // Bind before the parent model changes.
    let host_before = executor
        .config
        .read()
        .expect("delegated config lock")
        .clone();
    let bound_before = AgentBinder::bind(
        Arc::clone(&definition),
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: crate::agent::AgentCapabilities::default(),
        },
        &host_before,
    )
    .unwrap();

    executor.update_selection(
        ConversationModel::new(
            "moonshot-kimi",
            "kimi-parent-after",
            "kimi-oauth",
            AuthOrigin::Configured,
        ),
        rho_sdk::ReasoningLevel::High,
    );

    let host_after = executor
        .config
        .read()
        .expect("delegated config lock")
        .clone();
    assert_eq!(
        host_after.expect_conversation_model().provider,
        "moonshot-kimi"
    );
    assert_eq!(
        host_after.expect_conversation_model().model,
        "kimi-parent-after"
    );

    // Already-bound Claude runtime keeps definition model/tools; parent snapshot
    // is irrelevant once BoundRuntime::ClaudeCli is produced.
    match bound_before.runtime() {
        BoundRuntime::ClaudeCli {
            model,
            tools,
            inherit_claude_config,
            permission_mode,
            ..
        } => {
            assert_eq!(model.as_deref(), Some("opus"));
            assert_eq!(tools.as_slice(), ["Read".to_string()].as_slice());
            assert!(!*inherit_claude_config);
            assert_eq!(
                *permission_mode,
                rho_other_agents::permission::PermissionMode::Plan
            );
        }
        BoundRuntime::Rho { .. }
        | BoundRuntime::Antigravity { .. }
        | BoundRuntime::Devin { .. }
        | BoundRuntime::Kiro { .. } => {
            panic!("expected Claude bound runtime")
        }
    }
    assert!(bound_before.rho_config().is_none());

    // Re-bind after update_model: Claude model still comes from definition only.
    let bound_after = AgentBinder::bind(
        definition,
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: crate::agent::AgentCapabilities::default(),
        },
        &host_after,
    )
    .unwrap();
    match bound_after.runtime() {
        BoundRuntime::ClaudeCli {
            model,
            permission_mode,
            ..
        } => {
            assert_eq!(model.as_deref(), Some("opus"));
            // Permission mode is the only host field Claude bind snapshots.
            assert_eq!(
                *permission_mode,
                rho_other_agents::permission::PermissionMode::Plan
            );
        }
        BoundRuntime::Rho { .. }
        | BoundRuntime::Antigravity { .. }
        | BoundRuntime::Devin { .. }
        | BoundRuntime::Kiro { .. } => {
            panic!("expected Claude bound runtime")
        }
    }
    assert_ne!(host_after.expect_conversation_model().model, "opus");
    assert_ne!(
        host_after.expect_conversation_model().provider,
        "claude-code"
    );
}
