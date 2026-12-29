use std::{collections::BTreeSet, path::Path, str::FromStr};

use rho_providers::reasoning::ReasoningLevel;

use super::{
    catalog::AgentCatalogError,
    definition::{
        AgentDefinition, AgentId, AgentRuntimeSpec, AntigravityAgentConfig, ClaudeAgentConfig,
        ClaudeToolPolicy, DevinAgentConfig, KiroAgentConfig, ModelPolicy, ModelSelection,
        SessionModel, StarterHears, ToolPolicy,
    },
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::prompt_policy::PromptPolicy;

use rho_other_agents::runtime_options::RuntimeOptions;

#[path = "parser_tools.rs"]
mod tools;
use tools::{parse_closed_tools, validate_claude_tools, validate_rho_tools, CLAUDE_TOOLS_EXAMPLE};

const MAX_DESCRIPTION_LEN: usize = 1024;
const ANTIGRAVITY_TOOLS_EXAMPLE: &str = "tools: [read_file]";

#[derive(Default)]
struct RawDefinition {
    id: Option<String>,
    description: Option<String>,
    prompt: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    auth: Option<String>,
    model_policy: Option<String>,
    reasoning: Option<String>,
    runtime: Option<String>,
    inherit_claude_config: Option<bool>,
    fast: Option<bool>,
    tools: Option<RawTools>,
    starter_hears: Option<StarterHears>,
    session_model: Option<SessionModel>,
    compact_when_quiet: Option<bool>,
    options: Option<RuntimeOptions>,
}

enum RawTools {
    All,
    Names(Vec<String>),
}

pub(crate) fn parse_definition(
    path: &Path,
    fallback_id: &str,
    contents: &str,
) -> Result<AgentDefinition, AgentCatalogError> {
    let (frontmatter, body) = split_frontmatter(path, contents)?;
    let raw = parse_fields(path, &frontmatter)?;
    let id = AgentId::new(raw.id.as_deref().unwrap_or(fallback_id)).map_err(|error| {
        AgentCatalogError::at_field(path.to_path_buf(), "id", error.to_string())
    })?;
    let description = raw
        .description
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            AgentCatalogError::at_field(path.to_path_buf(), "description", "is required")
        })?;
    if description.chars().count() > MAX_DESCRIPTION_LEN {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "description",
            "must be at most 1024 characters",
        ));
    }
    let body = body.trim().to_string();
    let prompt = match raw.prompt.as_deref().unwrap_or("extend") {
        "extend" => PromptPolicy::Extend(body),
        "replace" if body.is_empty() => {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "prompt",
                "replace requires a non-empty Markdown body",
            ))
        }
        "replace" => PromptPolicy::Replace(body),
        value => {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "prompt",
                format!("unknown value '{value}'; expected extend or replace"),
            ))
        }
    };

    // Runtime is resolved before tools so tool vocabulary does not depend on
    // frontmatter key order.
    let runtime = match raw.runtime.as_deref() {
        None => AgentRuntime::Rho,
        Some(value) => AgentRuntime::from_str(value).map_err(|error| {
            AgentCatalogError::at_field(path.to_path_buf(), "runtime", error.to_string())
        })?,
    };

    match runtime {
        // agy only appends to its system prompt, and Devin and
        // Kiro keep their own.
        AgentRuntime::Antigravity | AgentRuntime::Devin | AgentRuntime::Kiro => {
            if let PromptPolicy::Replace(_) = &prompt {
                return Err(AgentCatalogError::at_field(
                    path.to_path_buf(),
                    "prompt",
                    format!("{runtime} cannot replace its system prompt; use extend"),
                ));
            }
        }
        AgentRuntime::Rho | AgentRuntime::ClaudeCli => {}
    }
    // Only its runtime's own agent runs a session on another runtime, so
    // an agent there would be started by no session, and, never offered
    // for delegation either, would run nowhere.
    let starter_hears = raw.starter_hears.unwrap_or_default();
    match (runtime, starter_hears) {
        (
            AgentRuntime::ClaudeCli
            | AgentRuntime::Antigravity
            | AgentRuntime::Devin
            | AgentRuntime::Kiro,
            StarterHears::Reports,
        ) => {
            let message = format!(
                "reports needs runtime: rho; another session never starts an agent of {runtime}"
            );
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "starter_hears",
                message,
            ));
        }
        (AgentRuntime::Rho, _) | (_, StarterHears::TurnEnds) => {}
    }
    let session_model = raw.session_model.unwrap_or_default();
    let compact_when_quiet = raw.compact_when_quiet.unwrap_or_default();
    if compact_when_quiet && runtime != AgentRuntime::Rho {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "compact_when_quiet",
            format!("true needs runtime: rho; {runtime} compacts its own conversations"),
        ));
    }
    let options = raw.options.unwrap_or_default();
    // What the runtime itself rules out; what its agent offers, its runs
    // check.
    rho_other_agents::runtime_options::check(runtime, &options, /*offered*/ None).map_err(
        |error| AgentCatalogError::at_field(path.to_path_buf(), "options", error.to_string()),
    )?;

    let model = parse_model_policy(
        path,
        runtime,
        raw.model,
        raw.provider,
        raw.auth,
        raw.fast.unwrap_or(false),
        raw.model_policy,
    )?;
    let reasoning = parse_reasoning(path, runtime, raw.reasoning)?;
    // Its starter's model and reasoning, which an agent's own would replace,
    // on rho's loop, where its starter's model runs.
    match (session_model, runtime, &model, reasoning) {
        (SessionModel::StartedSessions, ..)
        | (SessionModel::Starter, AgentRuntime::Rho, ModelPolicy::Inherit, None) => {}
        (
            SessionModel::Starter,
            AgentRuntime::ClaudeCli | AgentRuntime::Antigravity | AgentRuntime::Devin | AgentRuntime::Kiro,
            ..,
        ) => {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "session_model",
                format!("starter needs runtime: rho; {runtime} runs its own models"),
            ))
        }
        (SessionModel::Starter, AgentRuntime::Rho, ..) => {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "session_model",
                "starter opens on its starter's model and reasoning; drop the agent's own model and reasoning",
            ))
        }
    }
    Ok(AgentDefinition {
        id,
        description,
        prompt,
        runtime: parse_runtime_spec(
            path,
            runtime,
            raw.tools,
            raw.inherit_claude_config.unwrap_or(false),
            model,
            reasoning,
            options,
        )?,
        starter_hears,
        session_model,
        compact_when_quiet,
    })
}

fn parse_reasoning(
    path: &Path,
    runtime: AgentRuntime,
    reasoning: Option<String>,
) -> Result<Option<ReasoningLevel>, AgentCatalogError> {
    let unsupported = match runtime {
        AgentRuntime::Antigravity => {
            Some("antigravity has no reasoning setting; it uses agy's default thinking level")
        }
        AgentRuntime::Devin => Some("devin has no reasoning setting; its model sets its own"),
        AgentRuntime::Kiro => {
            Some("kiro has no reasoning setting; set its effortLevel under options instead")
        }
        AgentRuntime::Rho | AgentRuntime::ClaudeCli => None,
    };
    if let Some(message) = unsupported {
        if reasoning.is_some() {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "reasoning",
                message,
            ));
        }
        return Ok(None);
    }

    let reasoning = reasoning
        .map(|value| {
            value.parse::<ReasoningLevel>().map_err(|error| {
                AgentCatalogError::at_field(path.to_path_buf(), "reasoning", error.to_string())
            })
        })
        .transpose()?;
    if runtime == AgentRuntime::ClaudeCli {
        if let Some(level) = reasoning {
            // Claude effort accepts low/medium/high/xhigh/max only.
            if matches!(level, ReasoningLevel::Off | ReasoningLevel::Minimal) {
                return Err(AgentCatalogError::at_field(
                    path.to_path_buf(),
                    "reasoning",
                    format!(
                        "value '{level}' is not a Claude Code effort level; \
expected one of: low, medium, high, xhigh, max (omit to inherit Claude's default)"
                    ),
                ));
            }
        }
    }
    Ok(reasoning)
}

fn parse_model_policy(
    path: &Path,
    runtime: AgentRuntime,
    model: Option<String>,
    provider: Option<String>,
    auth: Option<String>,
    fast: bool,
    policy: Option<String>,
) -> Result<ModelPolicy, AgentCatalogError> {
    if runtime.is_external_cli() {
        if fast {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "fast",
                "is only valid with runtime: rho",
            ));
        }
        return parse_external_runtime_model_policy(path, runtime, model, provider, auth, policy);
    }

    let policy = policy
        .as_deref()
        .unwrap_or(if model.is_some() { "select" } else { "inherit" });
    if policy == "inherit" {
        if model.is_some() || provider.is_some() || auth.is_some() {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "model-policy",
                "inherit cannot specify model, provider, or auth",
            ));
        }
        // Fast mode belongs to a specific model; an inherited one would make
        // it depend on whatever the parent happens to run.
        if fast {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "fast",
                "requires a pinned model; set model (and provider) instead of model-policy: inherit",
            ));
        }
        return Ok(ModelPolicy::Inherit);
    }
    if !matches!(policy, "prefer" | "require" | "select") {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "model-policy",
            format!("unknown value '{policy}'; expected inherit, prefer, require, or select"),
        ));
    }
    let model = model
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            AgentCatalogError::at_field(
                path.to_path_buf(),
                "model",
                format!("is required by model-policy '{policy}'"),
            )
        })?;
    validate_model_name(path, &model)?;
    if provider
        .as_ref()
        .is_some_and(|value| value.is_empty() || value.chars().any(char::is_whitespace))
    {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "provider",
            "must be non-empty and contain no whitespace",
        ));
    }
    if auth
        .as_ref()
        .is_some_and(|value| value.is_empty() || value.chars().any(char::is_whitespace))
    {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "auth",
            "must be non-empty and contain no whitespace",
        ));
    }
    if let Some(auth_value) = auth.as_deref() {
        if rho_providers::provider::resolve_auth_mode(auth_value).is_none() {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "auth",
                format!("unknown auth profile '{auth_value}'"),
            ));
        }
        if let Some(provider_value) = provider.as_deref() {
            rho_providers::provider::resolve_profile_exact(provider_value, auth_value).map_err(
                |error| {
                    AgentCatalogError::at_field(
                        path.to_path_buf(),
                        "auth",
                        format!("is not valid for provider '{provider_value}': {error}"),
                    )
                },
            )?;
        }
    }
    let selection = ModelSelection {
        provider,
        model,
        auth,
        fast,
    };
    Ok(match policy {
        "prefer" => ModelPolicy::Prefer(selection),
        "require" => ModelPolicy::Require(selection),
        "select" => ModelPolicy::Select(selection),
        _ => unreachable!(),
    })
}

fn parse_external_runtime_model_policy(
    path: &Path,
    runtime: AgentRuntime,
    model: Option<String>,
    provider: Option<String>,
    auth: Option<String>,
    policy: Option<String>,
) -> Result<ModelPolicy, AgentCatalogError> {
    let runtime_name = runtime.as_str();
    if provider.is_some() {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "provider",
            format!(
                "is not valid with runtime: {runtime_name}; set model only (passed to the runtime as-is)"
            ),
        ));
    }
    if auth.is_some() {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "auth",
            format!(
                "is not valid with runtime: {runtime_name}; set model only (passed to the runtime as-is)"
            ),
        ));
    }
    if policy
        .as_deref()
        .is_some_and(|value| value != "inherit" && value != "select")
    {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "model-policy",
            format!(
                "with runtime: {runtime_name} expected inherit or select (or omit model-policy and set model)"
            ),
        ));
    }
    // Empty quoted models such as model: "" fail in parse_scalar already.
    // Still reject inherit + explicit model and select without model here.
    match (policy.as_deref(), model) {
        (Some("inherit"), Some(_)) => Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "model-policy",
            "inherit cannot specify model",
        )),
        (Some("select"), None) => Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "model",
            "is required by model-policy 'select'",
        )),
        (_, None) => Ok(ModelPolicy::Inherit),
        (_, Some(model)) => {
            validate_model_name(path, &model)?;
            if model.starts_with('@') {
                return Err(AgentCatalogError::at_field(
                    path.to_path_buf(),
                    "model",
                    format!(
                        "runtime: {runtime_name} does not resolve Rho model aliases; \
set a model name (for example opus or gpt-5.3-codex-high), not '{model}'"
                    ),
                ));
            }
            Ok(ModelPolicy::Select(ModelSelection {
                provider: None,
                model,
                auth: None,
                fast: false,
            }))
        }
    }
}

fn validate_model_name(path: &Path, model: &str) -> Result<(), AgentCatalogError> {
    if model.is_empty() {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "model",
            "must not be empty",
        ));
    }
    if model.chars().any(char::is_whitespace) {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "model",
            "must not contain whitespace",
        ));
    }
    Ok(())
}

/// Collects the runtime axis into one value: the harness plus the tool
/// vocabulary and settings only that harness accepts.
fn parse_runtime_spec(
    path: &Path,
    runtime: AgentRuntime,
    tools: Option<RawTools>,
    inherit_claude_config: bool,
    model: ModelPolicy,
    reasoning: Option<ReasoningLevel>,
    options: RuntimeOptions,
) -> Result<AgentRuntimeSpec, AgentCatalogError> {
    if runtime != AgentRuntime::ClaudeCli && inherit_claude_config {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "inherit_claude_config",
            "is only valid with runtime: claude-cli",
        ));
    }
    match runtime {
        AgentRuntime::Rho => {
            let tools = match tools.unwrap_or(RawTools::All) {
                RawTools::All => ToolPolicy::All,
                RawTools::Names(names) => ToolPolicy::Allow(validate_rho_tools(path, names)?),
            };
            Ok(AgentRuntimeSpec::Rho {
                tools,
                model,
                reasoning,
            })
        }
        AgentRuntime::ClaudeCli => {
            let tools = match tools {
                None => ClaudeToolPolicy::None,
                Some(RawTools::All) => {
                    return Err(AgentCatalogError::at_field(
                        path.to_path_buf(),
                        "tools",
                        format!(
                            "runtime: claude-cli does not support tools: all; list Claude tool names, for example {CLAUDE_TOOLS_EXAMPLE}"
                        ),
                    ))
                }
                Some(RawTools::Names(names)) => {
                    let names = validate_claude_tools(path, names)?;
                    if names.is_empty() {
                        ClaudeToolPolicy::None
                    } else {
                        ClaudeToolPolicy::Allow(names)
                    }
                }
            };
            Ok(AgentRuntimeSpec::ClaudeCli(ClaudeAgentConfig {
                tools,
                inherit_claude_config,
                model: pass_through_model(model),
                reasoning,
                options,
            }))
        }
        AgentRuntime::Antigravity => Ok(AgentRuntimeSpec::Antigravity(AntigravityAgentConfig {
            tools: parse_closed_tools(path, runtime, tools, ANTIGRAVITY_TOOLS_EXAMPLE)?,
            model: pass_through_model(model),
            options,
        })),
        // Devin runs its own tools on its VM, which Rho cannot narrow.
        AgentRuntime::Devin => match tools {
            None | Some(RawTools::All) => Ok(AgentRuntimeSpec::Devin(DevinAgentConfig {
                model: pass_through_model(model),
                options,
            })),
            Some(RawTools::Names(_)) => Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "tools",
                format!(
                    "{}; leave tools out",
                    rho_other_agents::devin_runtime::NO_TOOLS_LIST
                ),
            )),
        },
        // The permission mode fences Kiro's tools, not a definition's list.
        AgentRuntime::Kiro => match tools {
            None | Some(RawTools::All) => Ok(AgentRuntimeSpec::Kiro(KiroAgentConfig {
                model: pass_through_model(model),
                options,
            })),
            Some(RawTools::Names(_)) => Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "tools",
                format!(
                    "{}; leave tools out",
                    rho_other_agents::kiro_runtime::NO_TOOLS_LIST
                ),
            )),
        },
    }
}

fn pass_through_model(model: ModelPolicy) -> Option<String> {
    match model {
        ModelPolicy::Inherit => None,
        ModelPolicy::Select(selection)
        | ModelPolicy::Prefer(selection)
        | ModelPolicy::Require(selection) => Some(selection.model),
    }
}

fn split_frontmatter<'a>(
    path: &Path,
    contents: &'a str,
) -> Result<(Vec<&'a str>, String), AgentCatalogError> {
    let mut lines = contents.lines();
    if lines.next() != Some("---") {
        return Err(AgentCatalogError::at_path(
            path.to_path_buf(),
            "must start with '---' Markdown frontmatter",
        ));
    }
    let mut frontmatter = Vec::new();
    for line in lines.by_ref() {
        if line == "---" {
            return Ok((frontmatter, lines.collect::<Vec<_>>().join("\n")));
        }
        frontmatter.push(line);
    }
    Err(AgentCatalogError::at_path(
        path.to_path_buf(),
        "unterminated frontmatter",
    ))
}

fn parse_fields(path: &Path, lines: &[&str]) -> Result<RawDefinition, AgentCatalogError> {
    let mut raw = RawDefinition::default();
    let mut seen = BTreeSet::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        index += 1;
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with(char::is_whitespace) || line.trim_start().starts_with("- ") {
            return Err(AgentCatalogError::at_path(
                path.to_path_buf(),
                format!("invalid frontmatter syntax on line {}", index + 1),
            ));
        }
        let (key, value) = line.split_once(':').ok_or_else(|| {
            AgentCatalogError::at_path(
                path.to_path_buf(),
                format!("expected 'field: value' on line {}", index + 1),
            )
        })?;
        let key = key.trim();
        if !matches!(
            key,
            "id" | "description"
                | "prompt"
                | "model"
                | "provider"
                | "auth"
                | "model-policy"
                | "reasoning"
                | "runtime"
                | "inherit_claude_config"
                | "fast"
                | "tools"
                | "starter_hears"
                | "session_model"
                | "compact_when_quiet"
                | "options"
        ) {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                key,
                "unknown field",
            ));
        }
        if !seen.insert(key) {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                key,
                "duplicate field",
            ));
        }
        if key == "options" {
            raw.options = Some(parse_options(path, value, lines, &mut index)?);
            continue;
        }
        if key == "tools" && value.trim().is_empty() {
            let mut tools = Vec::new();
            while index < lines.len() {
                let item = lines[index];
                let Some(item) = item.strip_prefix("  - ") else {
                    break;
                };
                tools.push(parse_scalar(path, "tools", item)?);
                index += 1;
            }
            raw.tools = Some(RawTools::Names(tools));
            continue;
        }
        let value = parse_scalar(path, key, value.trim())?;
        match key {
            "id" => raw.id = Some(value),
            "description" => raw.description = Some(value),
            "prompt" => raw.prompt = Some(value),
            "model" => raw.model = Some(value),
            "provider" => raw.provider = Some(value),
            "auth" => raw.auth = Some(value),
            "model-policy" => raw.model_policy = Some(value),
            "reasoning" => raw.reasoning = Some(value),
            "runtime" => raw.runtime = Some(value),
            "inherit_claude_config" => {
                raw.inherit_claude_config = Some(parse_bool(path, "inherit_claude_config", &value)?)
            }
            "fast" => raw.fast = Some(parse_bool(path, "fast", &value)?),
            "tools" if value == "all" => raw.tools = Some(RawTools::All),
            "tools" => raw.tools = Some(RawTools::Names(parse_inline_list(path, &value)?)),
            "starter_hears" => raw.starter_hears = Some(parse_starter_hears(path, &value)?),
            "session_model" => raw.session_model = Some(parse_session_model(path, &value)?),
            "compact_when_quiet" => {
                raw.compact_when_quiet = Some(parse_bool(path, "compact_when_quiet", &value)?)
            }
            _ => unreachable!(),
        }
    }
    Ok(raw)
}

/// The `options:` block, whose `value` must be empty: one `id: value` per
/// line after it, indented two spaces, from `lines[*index]` on, which it
/// moves past them.
fn parse_options(
    path: &Path,
    value: &str,
    lines: &[&str],
    index: &mut usize,
) -> Result<RuntimeOptions, AgentCatalogError> {
    if !value.trim().is_empty() {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "options",
            "list one `id: value` per line under it, indented",
        ));
    }
    let mut options = std::collections::BTreeMap::new();
    while let Some(item) = lines.get(*index).and_then(|line| line.strip_prefix("  ")) {
        let (id, value) = item.split_once(':').ok_or_else(|| {
            AgentCatalogError::at_field(
                path.to_path_buf(),
                "options",
                format!("expected 'id: value' on line {}", *index + 1),
            )
        })?;
        let id = parse_scalar(path, "options", id.trim())?;
        let value = parse_scalar(path, "options", value.trim())?;
        if options.insert(id.clone(), value).is_some() {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "options",
                format!("duplicate option '{id}'"),
            ));
        }
        *index += 1;
    }
    if options.is_empty() {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "options",
            "list one `id: value` per line under it, indented",
        ));
    }
    Ok(options.into())
}

fn parse_starter_hears(path: &Path, value: &str) -> Result<StarterHears, AgentCatalogError> {
    StarterHears::from_front_matter(value).ok_or_else(|| {
        AgentCatalogError::at_field(
            path.to_path_buf(),
            "starter_hears",
            format!("unknown value '{value}'; expected turn_ends or reports"),
        )
    })
}

fn parse_session_model(path: &Path, value: &str) -> Result<SessionModel, AgentCatalogError> {
    SessionModel::from_front_matter(value).ok_or_else(|| {
        AgentCatalogError::at_field(
            path.to_path_buf(),
            "session_model",
            format!("unknown value '{value}'; expected started_sessions or starter"),
        )
    })
}

fn parse_bool(path: &Path, field: &str, value: &str) -> Result<bool, AgentCatalogError> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            field,
            format!("unknown value '{value}'; expected true or false"),
        )),
    }
}

fn parse_scalar(path: &Path, field: &str, value: &str) -> Result<String, AgentCatalogError> {
    if value.is_empty() {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            field,
            "must not be empty",
        ));
    }
    let quoted = (value.starts_with('"') && value.ends_with('"'))
        || (value.starts_with('\'') && value.ends_with('\''));
    if value.starts_with(['"', '\'']) && !quoted {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            field,
            "unterminated quoted value",
        ));
    }
    Ok(if quoted {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    })
}

/// Parses a bracket tools list like `[read_file, shell]` or `[Read, "Bash(git *)"]`.
/// Used by the in-TUI agent editor so draft tool text shares the parser's rules.
pub(crate) fn parse_tools_list_text(value: &str) -> Result<Vec<String>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(Vec::new());
    }
    let path = Path::new("<draft>");
    parse_inline_list(path, value).map_err(|error| error.message)
}

fn parse_inline_list(path: &Path, value: &str) -> Result<Vec<String>, AgentCatalogError> {
    if !value.starts_with('[') || !value.ends_with(']') {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "tools",
            "expected 'all', an inline list, or an indented sequence",
        ));
    }
    let inner = &value[1..value.len() - 1];
    if inner.trim().is_empty() {
        return Ok(Vec::new());
    }
    // Support quoted items so Claude patterns like "Bash(git *)" round-trip.
    parse_comma_separated_scalars(path, inner)
}

fn parse_comma_separated_scalars(
    path: &Path,
    inner: &str,
) -> Result<Vec<String>, AgentCatalogError> {
    let mut items = Vec::new();
    let mut current = String::new();
    let chars = inner.chars();
    let mut in_single = false;
    let mut in_double = false;
    for ch in chars {
        match ch {
            '\'' if !in_double => {
                in_single = !in_single;
                // Keep quotes so parse_scalar owns quote stripping and empty
                // quoted values such as "" still fail validation.
                current.push(ch);
            }
            '"' if !in_single => {
                in_double = !in_double;
                current.push(ch);
            }
            ',' if !in_single && !in_double => {
                items.push(parse_scalar(path, "tools", current.trim())?);
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if in_single || in_double {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "tools",
            "unterminated quoted value",
        ));
    }
    if !current.trim().is_empty() || !items.is_empty() {
        // Trailing comma yields an empty final item, which parse_scalar rejects.
        items.push(parse_scalar(path, "tools", current.trim())?);
    }
    Ok(items)
}

#[cfg(test)]
#[path = "parser_tests.rs"]
mod tests;
