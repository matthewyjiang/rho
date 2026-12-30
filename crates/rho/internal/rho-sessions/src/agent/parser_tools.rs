//! Tool lists of an agent definition, checked against its runtime's
//! vocabulary: Rho capabilities, Claude Code tool names and patterns, or a
//! closed list such as Antigravity's.

use std::{collections::BTreeSet, path::Path, str::FromStr};

use super::{
    super::{
        catalog::AgentCatalogError,
        definition::{ToolCapability, ToolCapabilitySet, BUILTIN_TOOL_CAPABILITIES},
    },
    RawTools,
};
use rho_other_agents::agent_runtime::AgentRuntime;

const RHO_TOOLS_EXAMPLE: &str = "tools: [read_file, shell]";
pub(super) const CLAUDE_TOOLS_EXAMPLE: &str = "tools: [Read, Edit, \"Bash(git *)\"]";

/// A closed vocabulary runtime's tools: required, nonempty, known, unique.
/// These harnesses enable every built-in by default and Rho fences only
/// classified names, so `tools: all` has no meaning.
pub(super) fn parse_closed_tools<T>(
    path: &Path,
    runtime: AgentRuntime,
    tools: Option<RawTools>,
    example: &str,
) -> Result<Vec<T>, AgentCatalogError>
where
    T: FromStr + Ord + Copy,
    T::Err: std::fmt::Display,
{
    let invalid =
        |message: String| AgentCatalogError::at_field(path.to_path_buf(), "tools", message);
    let names = match tools {
        None => {
            return Err(invalid(format!(
                "is required for runtime: {runtime} and must be a nonempty closed allow list, for example {example}"
            )))
        }
        Some(RawTools::All) => {
            return Err(invalid(format!(
                "runtime: {runtime} does not support tools: all; it enables every tool by default and Rho fences only classified names, so list closed snake_case names, for example {example}"
            )))
        }
        Some(RawTools::Names(names)) => names,
    };
    if names.is_empty() {
        return Err(invalid(format!(
            "runtime: {runtime} requires at least one tool, for example {example}"
        )));
    }
    let mut tools = Vec::with_capacity(names.len());
    let mut seen = BTreeSet::new();
    for name in names {
        let tool = T::from_str(&name).map_err(|error| invalid(error.to_string()))?;
        if !seen.insert(tool) {
            return Err(invalid(format!("duplicate tool '{name}'")));
        }
        tools.push(tool);
    }
    Ok(tools)
}

pub(super) fn validate_rho_tools(
    path: &Path,
    names: Vec<String>,
) -> Result<ToolCapabilitySet, AgentCatalogError> {
    let mut capabilities = ToolCapabilitySet::new();
    for name in names {
        if looks_like_claude_tool(&name) {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "tools",
                format!(
                    "tool '{name}' looks like a Claude Code tool name, but runtime is rho; use Rho capabilities, for example {RHO_TOOLS_EXAMPLE}"
                ),
            ));
        }
        let capability = ToolCapability::parse(name.clone());
        if matches!(capability, ToolCapability::Extension(_)) {
            let known = BUILTIN_TOOL_CAPABILITIES
                .iter()
                .map(ToolCapability::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "tools",
                format!(
                    "unknown tool '{name}' for runtime: rho; known tools: {known}. Example: {RHO_TOOLS_EXAMPLE}"
                ),
            ));
        }
        if !capabilities.insert(capability) {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "tools",
                format!("duplicate tool '{name}'"),
            ));
        }
    }
    Ok(capabilities)
}

pub(super) fn validate_claude_tools(
    path: &Path,
    names: Vec<String>,
) -> Result<Vec<String>, AgentCatalogError> {
    let mut tools = Vec::with_capacity(names.len());
    let mut seen = BTreeSet::new();
    for name in names {
        if looks_like_rho_tool(&name) {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "tools",
                format!(
                    "tool '{name}' is a Rho capability, but runtime is claude-cli; use Claude Code tool names, for example {CLAUDE_TOOLS_EXAMPLE}"
                ),
            ));
        }
        validate_claude_tool_shape(path, &name)?;
        if !seen.insert(name.clone()) {
            return Err(AgentCatalogError::at_field(
                path.to_path_buf(),
                "tools",
                format!("duplicate tool '{name}'"),
            ));
        }
        tools.push(name);
    }
    Ok(tools)
}

fn looks_like_claude_tool(name: &str) -> bool {
    name.contains('(')
        || name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_uppercase())
}

fn looks_like_rho_tool(name: &str) -> bool {
    // Exact Rho capability names only. Claude/MCP names may contain underscores.
    !matches!(
        ToolCapability::parse(name.to_string()),
        ToolCapability::Extension(_)
    )
}

fn validate_claude_tool_shape(path: &Path, name: &str) -> Result<(), AgentCatalogError> {
    let invalid = |reason: String| {
        AgentCatalogError::at_field(
            path.to_path_buf(),
            "tools",
            format!(
                "{reason}; Claude tools use names like Read, Edit, or Bash(git *). Example: {CLAUDE_TOOLS_EXAMPLE}"
            ),
        )
    };
    // Outer shape only: Tool or Tool(specifier). The interior of a specifier is
    // opaque non-control text except for CLI list delimiters that cannot
    // round-trip through `--allowedTools` unchanged. Reject control characters
    // anywhere and malformed outer names.
    if name.is_empty() {
        return Err(invalid("invalid Claude tool name ''".into()));
    }
    if name.chars().any(char::is_control) {
        return Err(invalid(format!("invalid Claude tool name '{name}'")));
    }
    if let Some(open_idx) = name.find('(') {
        if !name.ends_with(')') {
            return Err(invalid(format!(
                "invalid Claude tool name '{name}': specifier must end the name"
            )));
        }
        if open_idx == 0 {
            return Err(invalid(format!(
                "invalid Claude tool name '{name}': missing tool name before specifier"
            )));
        }
        // Only the first '(' opens the outer specifier; the matching final ')'
        // closes it. Interior bytes may contain nested parentheses.
        let tool = &name[..open_idx];
        let specifier = &name[open_idx + 1..name.len() - 1];
        validate_claude_base_name(path, tool)?;
        if specifier.chars().any(char::is_control) {
            return Err(invalid(format!(
                "invalid Claude tool specifier in '{name}'"
            )));
        }
        // Claude's CLI splits --allowedTools on commas and spaces. A pattern
        // containing those delimiters cannot round-trip unchanged, so reject it
        // at parse time with a clear error rather than silently reshaping it.
        if specifier.contains(',') {
            return Err(invalid(format!(
                "invalid Claude tool pattern '{name}': commas cannot round-trip through Claude --allowedTools"
            )));
        }
    } else if name.contains(')') {
        return Err(invalid(format!(
            "invalid Claude tool name '{name}': stray closing parenthesis"
        )));
    } else {
        // Base-name charset already rejects whitespace.
        validate_claude_base_name(path, name)?;
    }
    Ok(())
}

fn validate_claude_base_name(path: &Path, name: &str) -> Result<(), AgentCatalogError> {
    // Shape only. Plugins and MCP may introduce names, so parse does not use a
    // fixed catalog. Auto / Allow edits fail closed at spawn unless the name is
    // a proven no-prompt Claude built-in for that Rho approval class.
    if name.is_empty()
        || !name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic())
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(AgentCatalogError::at_field(
            path.to_path_buf(),
            "tools",
            format!(
                "invalid Claude tool name '{name}'; Claude tools use names like Read, Edit, or Bash(git *). Example: {CLAUDE_TOOLS_EXAMPLE}"
            ),
        ));
    }
    Ok(())
}
