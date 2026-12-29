//! Draft mutation tests for agent edit/save helpers.

use pretty_assertions::assert_eq;

use super::*;
use crate::agent::{
    parse_definition, AgentDefinition, AgentId, AgentRuntimeSpec, AntigravityAgentConfig,
    ClaudeAgentConfig, ClaudeToolPolicy, ModelPolicy, ModelSelection, ReasoningLevel,
    ToolCapability, ToolPolicy,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::antigravity_runtime::tools::AntigravityTool;
use rho_other_agents::prompt_policy::PromptPolicy;

fn rho_draft() -> AgentDefinition {
    AgentDefinition {
        id: AgentId::new("draft").unwrap(),
        description: "draft agent".into(),
        prompt: PromptPolicy::Extend("body".into()),
        runtime: AgentRuntimeSpec::Rho {
            tools: ToolPolicy::All,
            model: ModelPolicy::Inherit,
            reasoning: None,
        },
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    }
}

fn claude_draft() -> AgentDefinition {
    AgentDefinition {
        id: AgentId::new("claude-draft").unwrap(),
        description: "claude draft".into(),
        prompt: PromptPolicy::Extend("body".into()),
        runtime: AgentRuntimeSpec::ClaudeCli(ClaudeAgentConfig {
            options: Default::default(),
            tools: ClaudeToolPolicy::None,
            inherit_claude_config: false,
            model: None,
            reasoning: None,
        }),
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    }
}

// Covers: switching rho -> claude-cli drops incompatible fields
// Owner: agent edit
#[test]
fn switching_to_claude_cli_resets_incompatible_fields() {
    let mut draft = AgentDefinition {
        id: AgentId::new("switch").unwrap(),
        description: "switch agent".into(),
        prompt: PromptPolicy::Extend("body".into()),
        runtime: AgentRuntimeSpec::Rho {
            tools: ToolPolicy::Allow(
                [ToolCapability::ReadFile, ToolCapability::Shell]
                    .into_iter()
                    .collect(),
            ),
            model: ModelPolicy::Select(ModelSelection {
                provider: Some("openai".into()),
                model: "gpt-5.5".into(),
                auth: None,
                fast: false,
            }),
            reasoning: Some(ReasoningLevel::Off),
        },
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    };

    assert!(draft.switch_runtime_kind("claude-cli"));
    match &draft.runtime {
        AgentRuntimeSpec::ClaudeCli(config) => {
            assert_eq!(config.model.as_deref(), Some("gpt-5.5"));
            assert!(!config.inherit_claude_config);
            assert_eq!(config.reasoning, None);
            assert!(matches!(config.tools, ClaudeToolPolicy::None));
        }
        _ => panic!("expected claude runtime"),
    }
}

// Covers: switching to antigravity drops reasoning, forces an extend prompt
// and starts with no tools so save cannot emit an unfenced agent.
// Owner: agent edit
#[test]
fn switching_to_antigravity_resets_reasoning_and_requires_tools() {
    let mut draft = AgentDefinition {
        id: AgentId::new("switch-antigravity").unwrap(),
        description: "switch agent".into(),
        prompt: PromptPolicy::Replace("body".into()),
        runtime: AgentRuntimeSpec::Rho {
            tools: ToolPolicy::Allow(
                [ToolCapability::ReadFile, ToolCapability::Shell]
                    .into_iter()
                    .collect(),
            ),
            model: ModelPolicy::Select(ModelSelection {
                provider: Some("openai".into()),
                model: "gpt-5.3-codex-high".into(),
                auth: None,
                fast: false,
            }),
            reasoning: Some(ReasoningLevel::High),
        },
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    };

    assert!(draft.switch_runtime_kind("antigravity"));
    assert_eq!(draft.prompt, PromptPolicy::Extend("body".into()));
    match &draft.runtime {
        AgentRuntimeSpec::Antigravity(config) => {
            assert_eq!(config.model.as_deref(), Some("gpt-5.3-codex-high"));
            assert_eq!(config.tools, Vec::<AntigravityTool>::new());
        }
        other => panic!("expected antigravity runtime, got {other:?}"),
    }
    assert_eq!(draft.reasoning(), None);
    assert_eq!(
        draft.validate_for_edit().as_deref(),
        Some("antigravity agents need at least one tool")
    );
    draft.set_tools_text("[read_file]").unwrap();
    assert_eq!(
        draft.runtime,
        AgentRuntimeSpec::Antigravity(AntigravityAgentConfig {
            options: Default::default(),
            tools: vec![AntigravityTool::ReadFile],
            model: Some("gpt-5.3-codex-high".into()),
        })
    );
    assert_eq!(draft.validate_for_edit(), None);
    assert_eq!(
        draft.set_tools_text("[]").unwrap_err(),
        "antigravity agents need at least one tool"
    );
}

// Covers: switching claude-cli -> rho resets tools and keeps model/reasoning
// Owner: agent edit
#[test]
fn switching_to_rho_keeps_compatible_fields() {
    let mut draft = AgentDefinition {
        id: AgentId::new("back").unwrap(),
        description: "back agent".into(),
        prompt: PromptPolicy::Extend("body".into()),
        runtime: AgentRuntimeSpec::ClaudeCli(ClaudeAgentConfig {
            options: Default::default(),
            tools: ClaudeToolPolicy::Allow(vec!["Read".into()]),
            inherit_claude_config: true,
            model: Some("opus".into()),
            reasoning: Some(ReasoningLevel::High),
        }),
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    };

    assert!(draft.switch_runtime_kind("rho"));
    match &draft.runtime {
        AgentRuntimeSpec::Rho {
            tools,
            model,
            reasoning,
        } => {
            assert!(matches!(tools, ToolPolicy::All));
            assert!(matches!(model, ModelPolicy::Select(_)));
            assert_eq!(*reasoning, Some(ReasoningLevel::High));
        }
        _ => panic!("expected rho runtime"),
    }
}

// Covers: save round-trips and rejects stale sources
// Owner: agent edit
#[test]
fn save_definition_round_trips_and_detects_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("draft.md");
    let draft = rho_draft();
    let original = "---\ndescription: old\n---\nold body\n";
    std::fs::write(&path, original).unwrap();

    let contents = save_definition(&draft, &path, original).unwrap();
    let reparsed = parse_definition(&path, "draft", &contents).unwrap();
    assert_eq!(reparsed, draft);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
    assert_eq!(
        save_definition(&draft, &path, original).unwrap_err(),
        SaveDefinitionError::Conflict
    );
    assert!(path.with_file_name(".draft.md.rho-edit.lock").exists());
}

// Covers: unlinking the sidecar on drop would split lock identity; a held
// writer, a failed contender, and a later writer must share one inode.
// Owner: agent edit lock
#[test]
fn save_lock_survives_drop_and_rejects_a_contender() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("draft.md");
    let lock_path = crate::edit_lock::edit_lock_path(&path);
    let held = acquire_agent_file_lock(&path).unwrap();
    assert!(lock_path.exists());
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&lock_path).unwrap().ino()
    };

    let contender = save_definition(&rho_draft(), &path, "");
    assert!(matches!(contender, Err(SaveDefinitionError::Busy)));
    assert!(!path.exists());

    drop(held);
    assert!(lock_path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(&lock_path).unwrap().ino(), inode);
    }

    let contents = save_definition(&rho_draft(), &path, "").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
    assert!(lock_path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(&lock_path).unwrap().ino(), inode);
    }
}

// Covers: saving through a symlink cannot modify the linked target
// Owner: agent edit
#[cfg(unix)]
#[test]
fn save_definition_rejects_a_symlink_destination() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.md");
    let path = dir.path().join("draft.md");
    let original = "---\ndescription: target\n---\nbody\n";
    std::fs::write(&target, original).unwrap();
    symlink(&target, &path).unwrap();

    let error = save_definition(&rho_draft(), &path, original).unwrap_err();
    assert!(matches!(error, SaveDefinitionError::Write(_)));
    assert_eq!(std::fs::read_to_string(target).unwrap(), original);
}

// Covers: tools text round-trips for both runtimes
// Owner: agent edit
#[test]
fn tools_text_round_trips_for_rho_and_claude() {
    let mut rho = rho_draft();
    rho.set_tools_text("[read_file, shell]").unwrap();
    match &rho.runtime {
        AgentRuntimeSpec::Rho {
            tools: ToolPolicy::Allow(capabilities),
            ..
        } => {
            assert!(capabilities.contains(&ToolCapability::ReadFile));
            assert!(capabilities.contains(&ToolCapability::Shell));
        }
        _ => panic!("expected rho allow tools"),
    }
    assert_eq!(rho.tools_text(), "[read_file, shell]");

    let mut claude = claude_draft();
    claude.set_tools_text("[Read, Edit]").unwrap();
    assert_eq!(claude.tools_text(), "[Read, Edit]");
}

// Covers: toggling a tool flips membership per runtime; rho `all` expands to
// the built-in set on the first removal and `set_tools_all` restores it.
// Owner: agent edit
#[test]
fn toggle_tool_flips_membership_per_runtime() {
    let mut rho = rho_draft();
    rho.toggle_tool("shell").unwrap();
    match &rho.runtime {
        AgentRuntimeSpec::Rho {
            tools: ToolPolicy::Allow(set),
            ..
        } => {
            assert_eq!(set.len(), BUILTIN_TOOL_CAPABILITIES.len() - 1);
            assert!(!set.contains(&ToolCapability::Shell));
        }
        other => panic!("expected allow set, got {other:?}"),
    }
    rho.toggle_tool("shell").unwrap();
    assert!(matches!(
        &rho.runtime,
        AgentRuntimeSpec::Rho { tools: ToolPolicy::Allow(set), .. } if set.contains(&ToolCapability::Shell)
    ));
    assert_eq!(
        rho.toggle_tool("Read").unwrap_err(),
        "unknown tool 'Read' for runtime: rho"
    );
    let narrow: ToolCapabilitySet = [ToolCapability::ReadFile].into_iter().collect();
    match rho.toggle_tools_all(narrow.clone()) {
        ToolsAllToggle::TurnedOn { replaced } => {
            assert_eq!(replaced.len(), BUILTIN_TOOL_CAPABILITIES.len())
        }
        other => panic!("expected TurnedOn, got {other:?}"),
    }
    assert!(matches!(
        rho.runtime,
        AgentRuntimeSpec::Rho {
            tools: ToolPolicy::All,
            ..
        }
    ));
    assert_eq!(
        rho.toggle_tools_all(narrow.clone()),
        ToolsAllToggle::TurnedOff
    );
    assert_eq!(
        rho.runtime,
        AgentRuntimeSpec::Rho {
            tools: ToolPolicy::Allow(narrow),
            model: ModelPolicy::Inherit,
            reasoning: None,
        }
    );

    let mut claude = claude_draft();
    claude.toggle_tool("Read").unwrap();
    claude.toggle_tool("Bash(git *)").unwrap();
    assert_eq!(
        claude.tools_text(),
        "[Read, Bash(git *)]",
        "unoffered names must survive the toggle so free-text edits see them"
    );
    claude.toggle_tool("Read").unwrap();
    claude.toggle_tool("Bash(git *)").unwrap();
    assert_eq!(claude.tools_text(), "[]");
    assert_eq!(
        claude.toggle_tools_all(ToolCapabilitySet::new()),
        ToolsAllToggle::Unsupported
    );

    let mut antigravity = rho_draft();
    assert!(antigravity.switch_runtime_kind("antigravity"));
    assert!(antigravity.toggle_tool("invoke_subagent").is_err());
    antigravity.toggle_tool("run_command").unwrap();
    antigravity.toggle_tool("read_file").unwrap();
    assert_eq!(antigravity.tools_text(), "[run_command, read_file]");
    antigravity.toggle_tool("run_command").unwrap();
    assert_eq!(antigravity.tools_text(), "[read_file]");
}

// Covers: prompt policy preserves body
// Owner: agent edit
#[test]
fn prompt_policy_choice_preserves_body() {
    let mut draft = rho_draft();
    draft.prompt = PromptPolicy::Extend("keep me".into());
    assert!(draft.set_prompt_policy_kind("replace"));
    assert_eq!(draft.prompt, PromptPolicy::Replace("keep me".into()));
}

// Covers: validate_for_edit flags parser constraints early
// Owner: agent edit
#[test]
fn validate_for_edit_flags_overlong_description_and_empty_replace() {
    let mut draft = rho_draft();
    assert_eq!(draft.validate_for_edit(), None);
    draft.description = "x".repeat(1025);
    assert_eq!(
        draft.validate_for_edit().as_deref(),
        Some("description must be at most 1024 characters")
    );
    draft.description = "ok".into();
    draft.prompt = PromptPolicy::Replace(String::new());
    assert_eq!(
        draft.validate_for_edit().as_deref(),
        Some("prompt policy 'replace' requires a non-empty prompt body")
    );
}

// Covers: save rejects invalid drafts before writing
// Owner: agent edit
#[test]
fn save_definition_rejects_empty_replace_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.md");
    let draft = AgentDefinition {
        id: AgentId::new("bad").unwrap(),
        description: "bad draft".into(),
        prompt: PromptPolicy::Replace(String::new()),
        runtime: AgentRuntimeSpec::Rho {
            tools: ToolPolicy::All,
            model: ModelPolicy::Inherit,
            reasoning: None,
        },
        starter_hears: crate::agent::StarterHears::TurnEnds,
        session_model: crate::agent::SessionModel::StartedSessions,
        compact_when_quiet: false,
    };
    let error = save_definition(&draft, &path, "").unwrap_err();
    assert!(matches!(error, SaveDefinitionError::Validation(_)));
    assert!(!path.exists());
}

// Covers: same runtime switch is a no-op
// Owner: agent edit
#[test]
fn switching_to_same_runtime_is_noop() {
    let mut draft = rho_draft();
    let before = draft.clone();
    assert!(draft.switch_runtime_kind("rho"));
    assert_eq!(draft, before);
    assert_eq!(draft.runtime.runtime(), AgentRuntime::Rho);
}

// Covers: auth selection pins profile and fills provider when needed
// Owner: agent edit
#[test]
fn set_auth_selection_pins_profile_and_provider() {
    let mut draft = rho_draft();
    draft.set_model_text("grok-4.5".into());
    assert!(draft.set_auth_selection(Some("xai-oauth".into())));
    assert_eq!(draft.provider_text(), "xai");
    assert_eq!(draft.auth_text(), "xai-oauth");
    assert!(draft.set_auth_selection(None));
    assert_eq!(draft.auth_text(), "");
    assert_eq!(draft.provider_text(), "xai");
}

// Covers: provider change drops auth pins that no longer fit
// Owner: agent edit
#[test]
fn set_provider_text_clears_incompatible_auth() {
    let mut draft = rho_draft();
    draft.set_model_text("grok-4.5".into());
    assert!(draft.set_auth_selection(Some("xai-oauth".into())));
    draft.set_provider_text("openai".into());
    assert_eq!(draft.provider_text(), "openai");
    assert_eq!(draft.auth_text(), "");
}

// Covers: set_model_selection keeps compatible auth and clears incompatible
// Owner: agent edit
#[test]
fn set_model_selection_preserves_compatible_auth_only() {
    let mut draft = rho_draft();
    draft.set_model_selection(Some(ModelSelection {
        provider: Some("xai".into()),
        model: "grok-4.5".into(),
        auth: Some("xai-oauth".into()),
        fast: false,
    }));
    assert_eq!(draft.auth_text(), "xai-oauth");

    let mut next = draft.current_selection();
    next.provider = Some("openai".into());
    next.model = "gpt-5.5".into();
    next.auth = next.auth.filter(|auth| {
        rho_providers::provider::provider_accepts_auth(next.provider.as_deref().unwrap(), auth)
    });
    draft.set_model_selection(Some(next));
    assert_eq!(draft.provider_text(), "openai");
    assert_eq!(draft.model_text(), "gpt-5.5");
    assert_eq!(draft.auth_text(), "");
}

// Covers: an unpinned auth offers fast mode only when every provider login
// serves it, since bind may pick any of them; a pinned auth must serve it.
// Owner: agent editor
#[test]
fn fast_mode_available_requires_every_login_when_auth_is_unset() {
    for (provider, model, auth, expected) in [
        ("xai", "grok-4.7", None, false),
        ("xai", "grok-4.7", Some("xai-oauth"), true),
        ("xai", "grok-4.7", Some("xai-api-key"), false),
        ("openai-codex", "gpt-5.6-sol", None, true),
        ("openai-codex", "gpt-5.3-codex", None, false),
        ("not-a-provider", "gpt-5.5", None, false),
    ] {
        let draft = AgentDefinition {
            runtime: AgentRuntimeSpec::Rho {
                tools: ToolPolicy::All,
                model: ModelPolicy::Select(ModelSelection {
                    provider: Some(provider.into()),
                    model: model.into(),
                    auth: auth.map(Into::into),
                    fast: false,
                }),
                reasoning: None,
            },
            ..rho_draft()
        };
        assert_eq!(
            draft.fast_mode_available(),
            expected,
            "{provider}/{model} {auth:?}"
        );
    }
}

/// An edit [`an_edit_that_conflicts_resets_what_only_rho_takes`] makes.
#[derive(Clone, Copy, Debug)]
enum Edit {
    Runtime(&'static str),
    ModelPolicy(&'static str),
    Reasoning(&'static str),
}

// Covers: an edit to a Rho agent that reports to its starter and opens on
// its starter's model resets what the edit makes invalid, so the editor's
// save is not refused: another runtime resets `starter_hears`,
// `session_model` and `compact_when_quiet`, which only Rho takes; a model or reasoning of the
// agent's own resets `session_model`, which they would replace. An edit
// that conflicts with none keeps all.
// Owner: agent edit
#[test]
fn an_edit_that_conflicts_resets_what_only_rho_takes() {
    use crate::agent::{SessionModel, StarterHears};
    let orchestrator = parse_definition(
        std::path::Path::new("agent.md"),
        "agent",
        "---\ndescription: demo\nstarter_hears: reports\nsession_model: starter\ncompact_when_quiet: true\n---\nbody\n",
    )
    .unwrap();
    let edited = |edit: Edit| {
        let mut draft = orchestrator.clone();
        let applied = match edit {
            Edit::Runtime(runtime) => draft.switch_runtime_kind(runtime),
            Edit::ModelPolicy(policy) => draft.set_model_policy_kind(policy),
            Edit::Reasoning(level) => draft.set_reasoning_kind(level),
        };
        assert!(applied, "{edit:?}");
        let saved = parse_definition(
            std::path::Path::new("agent.md"),
            "agent",
            &serialize_definition(&draft),
        );
        // A draft may still lack what another field needs, as an
        // Antigravity agent its tools; only these fields count here.
        let refused = saved
            .err()
            .and_then(|error| error.field)
            .is_some_and(|field| {
                ["starter_hears", "session_model", "compact_when_quiet"].contains(&field.as_str())
            });
        (
            draft.starter_hears,
            draft.session_model,
            draft.compact_when_quiet,
            refused,
        )
    };
    let kept = (StarterHears::Reports, SessionModel::Starter, true, false);
    let no_model = (
        StarterHears::Reports,
        SessionModel::StartedSessions,
        true,
        false,
    );
    let off_rho = (
        StarterHears::TurnEnds,
        SessionModel::StartedSessions,
        false,
        false,
    );

    assert_eq!(
        [
            Edit::Runtime("rho"),
            Edit::Runtime("claude-cli"),
            Edit::Runtime("antigravity"),
            Edit::ModelPolicy("inherit"),
            Edit::ModelPolicy("select"),
            Edit::Reasoning("inherit"),
            Edit::Reasoning("high"),
        ]
        .map(edited),
        [kept, off_rho, off_rho, kept, no_model, kept, no_model,]
    );
}

// Covers: what a text editor saves between rho's read of an agent file and its
// save or delete stays, and is a conflict.
// Owner: agent edit
#[test]
fn an_edit_saved_meanwhile_is_a_conflict_and_stays() {
    let original = "---\ndescription: old\n---\nold body\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("draft.md");
    let save = |path: &Path| save_definition(&rho_draft(), path, original).map(drop);
    let delete = |path: &Path| remove_agent_file(path, |current| current == original);
    for change in [&save as &dyn Fn(&Path) -> _, &delete] {
        std::fs::write(&path, original).unwrap();
        let theirs = path.clone();
        rho_atomic_file::meanwhile::before_next(move || {
            std::fs::write(theirs, "theirs").unwrap();
        });
        assert_eq!(change(&path), Err(SaveDefinitionError::Conflict));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theirs");
    }
}
