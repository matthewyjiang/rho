use pretty_assertions::assert_eq;

use super::*;
use rho_other_agents::antigravity_runtime::tools::AntigravityTool;
use rho_other_agents::prompt_policy::PromptPolicy;
use rho_sessions::agent::{
    AgentId, AntigravityAgentConfig, ClaudeAgentConfig, ClaudeToolPolicy, ModelPolicy,
    ToolCapability,
};

fn draft(runtime: AgentRuntimeSpec) -> AgentDefinition {
    AgentDefinition {
        id: AgentId::new("draft").unwrap(),
        description: "draft".into(),
        prompt: PromptPolicy::Extend("body".into()),
        runtime,
        starter_hears: rho_sessions::agent::StarterHears::TurnEnds,
        session_model: rho_sessions::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    }
}

/// Values of the rows marked on, with the per-tool row prefix stripped.
fn on_values(picker: &UiPicker) -> Vec<&str> {
    picker
        .items
        .iter()
        .filter(|item| item.badge.is_some())
        .map(|item| {
            item.value
                .strip_prefix(AGENT_TOOL_ROW_PREFIX)
                .unwrap_or(item.value.as_str())
        })
        .collect()
}

// Covers: each runtime's tools picker lists its own vocabulary, marks the
// draft's current allow list, and keeps Claude names Rho does not offer so a
// hand-written specifier can be switched off without retyping the list.
// Owner: tui agent tools picker
#[test]
fn tools_picker_marks_current_allow_list_per_runtime() {
    struct Case {
        name: &'static str,
        runtime: AgentRuntimeSpec,
        expected_on: Vec<&'static str>,
        expected_len: usize,
    }
    let cases = [
        Case {
            name: "rho all marks every row",
            runtime: AgentRuntimeSpec::Rho {
                tools: ToolPolicy::All,
                model: ModelPolicy::Inherit,
                reasoning: None,
            },
            expected_on: std::iter::once(AGENT_TOOL_ALL)
                .chain(BUILTIN_TOOL_CAPABILITIES.iter().map(ToolCapability::as_str))
                .collect(),
            expected_len: BUILTIN_TOOL_CAPABILITIES.len() + 1,
        },
        Case {
            name: "rho allow marks listed rows only",
            runtime: AgentRuntimeSpec::Rho {
                tools: ToolPolicy::Allow(
                    [ToolCapability::ReadFile, ToolCapability::Shell]
                        .into_iter()
                        .collect(),
                ),
                model: ModelPolicy::Inherit,
                reasoning: None,
            },
            expected_on: vec!["read_file", "shell"],
            expected_len: BUILTIN_TOOL_CAPABILITIES.len() + 1,
        },
        Case {
            name: "claude keeps an unoffered specifier row",
            runtime: AgentRuntimeSpec::ClaudeCli(ClaudeAgentConfig {
                options: Default::default(),
                tools: ClaudeToolPolicy::Allow(vec!["Read".into(), "Bash(git *)".into()]),
                inherit_claude_config: false,
                model: None,
                reasoning: None,
            }),
            expected_on: vec!["Read", "Bash(git *)"],
            expected_len: claude_tools::CLAUDE_TOOLS.len() + 2,
        },
        Case {
            name: "antigravity lists the closed set",
            runtime: AgentRuntimeSpec::Antigravity(AntigravityAgentConfig {
                options: Default::default(),
                tools: vec![AntigravityTool::RunCommand],
                model: None,
            }),
            expected_on: vec![AntigravityTool::RunCommand.as_name()],
            expected_len: AntigravityTool::ALL.len(),
        },
    ];
    for case in cases {
        let picker = agent_tools_picker(&draft(case.runtime));
        assert_eq!(on_values(&picker), case.expected_on, "{}", case.name);
        assert_eq!(picker.items.len(), case.expected_len, "{}", case.name);
        assert!(picker.space_confirms_selection(), "{}", case.name);
    }
}

// Covers: only Claude offers the free-text escape and only Rho offers `all`.
// Owner: tui agent tools picker
#[test]
fn tools_picker_escape_rows_follow_runtime() {
    let rho = agent_tools_picker(&draft(AgentRuntimeSpec::Rho {
        tools: ToolPolicy::All,
        model: ModelPolicy::Inherit,
        reasoning: None,
    }));
    let claude = agent_tools_picker(&draft(AgentRuntimeSpec::ClaudeCli(ClaudeAgentConfig {
        options: Default::default(),
        tools: ClaudeToolPolicy::None,
        inherit_claude_config: false,
        model: None,
        reasoning: None,
    })));
    let antigravity = agent_tools_picker(&draft(AgentRuntimeSpec::Antigravity(
        AntigravityAgentConfig {
            options: Default::default(),
            tools: vec![AntigravityTool::ReadFile],
            model: None,
        },
    )));
    let has = |picker: &UiPicker, value: &str| picker.items.iter().any(|item| item.value == value);
    assert!(has(&rho, AGENT_TOOL_ALL));
    assert!(!has(&rho, AGENT_TOOL_OTHER));
    assert!(!has(&claude, AGENT_TOOL_ALL));
    assert!(has(&claude, AGENT_TOOL_OTHER));
    assert!(!has(&antigravity, AGENT_TOOL_ALL));
    assert!(!has(&antigravity, AGENT_TOOL_OTHER));
}
