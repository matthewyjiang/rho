use std::sync::Arc;

use pretty_assertions::assert_eq;

use super::{AgentBinder, AgentInvocation, AgentRole};
use crate::{
    agent::{
        AgentCapabilities, AgentDefinition, AgentId, AgentRuntimeSpec, DevinAgentConfig,
        SessionModel, StarterHears,
    },
    config::Config,
};
use rho_other_agents::prompt_policy::PromptPolicy;
use rho_other_agents::{permission::PermissionMode, runtime_options::RuntimeOptions};
use rho_workflow::{AgentRuntime, ResolvedAgent};

fn macos() -> RuntimeOptions {
    std::collections::BTreeMap::from([("platform".to_owned(), "macos".to_owned())]).into()
}

fn frozen(options: RuntimeOptions) -> ResolvedAgent {
    ResolvedAgent {
        agent_id: "devin-fixture".into(),
        fingerprint: "0".repeat(64),
        runtime: AgentRuntime::Devin,
        source_origin: "project".into(),
        trust_required: false,
        plugin_trust_required: false,
        prompt_policy: "extend:frozen".into(),
        provider: None,
        model: None,
        reasoning: None,
        step_limit: 9,
        capabilities: Default::default(),
        permission_ceiling: "bypass".into(),
        auth_profile: None,
        fast: false,
        executable: None,
        executable_identity: None,
        arguments: rho_other_agents::devin_runtime::executable::SERVER_ARGS
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect(),
        options: options.into(),
    }
}

// Covers: a Devin agent opens its sessions with the options its definition
// sets, and a workflow node with the ones its plan froze; a plan frozen
// with none saves no `options` key, so plans from before options keep the
// hash they were saved with.
// Owner: agent binding (definition and frozen-plan options).
#[test]
fn an_agent_opens_its_sessions_with_its_definitions_or_plans_options() {
    let host = Config {
        permission_mode: PermissionMode::Bypass,
        ..Config::default()
    };
    let definition = Arc::new(AgentDefinition {
        id: AgentId::new("devin-fixture").unwrap(),
        description: "devin".into(),
        prompt: PromptPolicy::Extend(String::new()),
        runtime: AgentRuntimeSpec::Devin(DevinAgentConfig {
            model: None,
            options: macos(),
        }),
        starter_hears: StarterHears::TurnEnds,
        session_model: SessionModel::StartedSessions,
        compact_when_quiet: false,
    });
    let bound = AgentBinder::bind(
        definition,
        AgentInvocation {
            role: AgentRole::Delegated,
            available_tools: AgentCapabilities::all_host_tools(),
        },
        &host,
    )
    .unwrap();
    let thawed = AgentBinder::bind_frozen(
        &frozen(macos()),
        &host,
        &AgentCapabilities::all_host_tools(),
    )
    .unwrap();
    let saved = serde_json::to_value(frozen(RuntimeOptions::default())).unwrap();

    assert_eq!(
        (
            bound.runtime_options(),
            thawed.runtime_options(),
            saved.get("options"),
        ),
        (Some(&macos()), Some(&macos()), None),
    );
}
