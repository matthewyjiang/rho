use pretty_assertions::assert_eq;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

use super::*;

fn round_trips<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(
    value: T,
    wire: Value,
) {
    assert_eq!(serde_json::to_value(&value).unwrap(), wire);
    assert_eq!(serde_json::from_value::<T>(wire).unwrap(), value);
}

// Covers: a listed agent travels with its tools tagged by `type`, its
// override's model in the `rho/config` model shape, and absent optionals
// left out, so rho-ui reads one shape for a plugin agent with a refused
// override and an internal agent without one. Owner: protocol wire
// contract.
#[test]
fn an_agent_list_round_trips_through_its_wire_form() {
    let list = AgentsListResponse::new(
        vec![
            AgentInfo::new(
                "review".into(),
                AgentOrigin::UserPlugin,
                Some("/home/u/.agents/plugins/kit/rho/agents/review.md".into()),
                Some("kit".into()),
                AgentAccess::ModelOnly,
                AgentRuntime::Rho,
                "Reviews diffs".into(),
                AgentModel::new(
                    AgentModelPolicy::Prefer,
                    Some("anthropic".into()),
                    Some("claude-opus".into()),
                    None,
                ),
                Some(AgentModelOverride::new(
                    ModelSelection::ClaudeCli { model: None },
                    Some(ReasoningLevel::High),
                    Some("only internal agents can switch runtime".into()),
                )),
                /*requires_own_model*/ false,
                /*accepts_claude_cli*/ false,
                Some(ReasoningLevel::Medium),
                AgentTools::Only {
                    names: vec!["read".into(), "grep".into()],
                },
                /*fast*/ false,
                /*inherits_claude_config*/ false,
                AgentPrompt::new(AgentPromptPolicy::Extend, "Review.".into()),
            )
            .with_runtimes(vec![AgentRuntime::Rho, AgentRuntime::ClaudeCli]),
            AgentInfo::new(
                "advisor".into(),
                AgentOrigin::Internal,
                None,
                None,
                AgentAccess::Internal,
                AgentRuntime::Rho,
                "Advises".into(),
                AgentModel::new(AgentModelPolicy::Inherit, None, None, None),
                /*model_override*/ None,
                /*requires_own_model*/ true,
                /*accepts_claude_cli*/ true,
                /*reasoning*/ None,
                AgentTools::All,
                /*fast*/ false,
                /*inherits_claude_config*/ false,
                AgentPrompt::new(AgentPromptPolicy::Replace, "You advise.".into()),
            ),
        ],
        vec![SkippedAgentFile::new(
            "/home/u/.rho/agents/bad.md".into(),
            Some("description".into()),
            "description is required".into(),
        )],
    );
    let wire = json!({
        "agents": [
            {
                "id": "review",
                "origin": "user_plugin",
                "path": "/home/u/.agents/plugins/kit/rho/agents/review.md",
                "plugin": "kit",
                "access": "model_only",
                "runtime": "rho",
                "description": "Reviews diffs",
                "model": {
                    "policy": "prefer",
                    "provider": "anthropic",
                    "model": "claude-opus",
                },
                "model_override": {
                    "model": { "runtime": "claude-cli" },
                    "reasoning": "high",
                    "problem": "only internal agents can switch runtime",
                },
                "requires_own_model": false,
                "accepts_claude_cli": false,
                "reasoning": "medium",
                "tools": { "type": "only", "names": ["read", "grep"] },
                "fast": false,
                "inherits_claude_config": false,
                "prompt": { "policy": "extend", "text": "Review." },
                "runtimes": ["rho", "claude-cli"],
            },
            {
                "id": "advisor",
                "origin": "internal",
                "access": "internal",
                "runtime": "rho",
                "description": "Advises",
                "model": { "policy": "inherit" },
                "requires_own_model": true,
                "accepts_claude_cli": true,
                "tools": { "type": "all" },
                "fast": false,
                "inherits_claude_config": false,
                "prompt": { "policy": "replace", "text": "You advise." },
            },
        ],
        "skipped": [
            {
                "path": "/home/u/.rho/agents/bad.md",
                "field": "description",
                "message": "description is required",
            },
        ],
    });
    round_trips(list, wire);
}
