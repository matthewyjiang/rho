//! Declarative selection of the tool events a hook cares about.
//!
//! Matching stays deliberately small: an exact canonical tool name or one
//! trailing `*`. There is no expression language, so what a hook selects is
//! obvious from the file and cannot depend on internal or display names.

/// Why a `tools` list was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolMatcherError {
    Empty,
    BlankPattern,
    UnsupportedGlob {
        pattern: String,
    },
    UnknownTool {
        pattern: String,
    },
    /// A tool of a server the user set up, which no hook can name.
    ServerTool {
        pattern: String,
        kind: ServerTools,
    },
}

/// Which servers' tools a pattern names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerTools {
    Mcp,
    OpenApi,
}

impl ServerTools {
    /// The kind whose tools `pattern` names, by the prefix they all have.
    fn named_by(pattern: &str) -> Option<Self> {
        if pattern.starts_with("mcp__") {
            Some(Self::Mcp)
        } else if pattern.starts_with("openapi__") {
            Some(Self::OpenApi)
        } else {
            None
        }
    }
}

impl std::fmt::Display for ServerTools {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Mcp => "MCP",
            Self::OpenApi => "OpenAPI",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Pattern {
    Exact(String),
    Prefix(String),
}

/// Which tools a hook applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolMatcher {
    patterns: Option<Vec<Pattern>>,
}

impl ToolMatcher {
    /// Matches every tool. This is what omitting `tools` means.
    pub fn any() -> Self {
        Self { patterns: None }
    }

    /// Builds a matcher, rejecting names outside `canonical` so a typo fails at
    /// load rather than silently never matching.
    pub fn new(patterns: Vec<String>, canonical: &[&str]) -> Result<Self, ToolMatcherError> {
        if patterns.is_empty() {
            return Err(ToolMatcherError::Empty);
        }
        let mut parsed = Vec::with_capacity(patterns.len());
        for pattern in patterns {
            parsed.push(parse_pattern(&pattern, canonical)?);
        }
        Ok(Self {
            patterns: Some(parsed),
        })
    }

    pub fn matches(&self, tool: &str) -> bool {
        let Some(patterns) = &self.patterns else {
            return true;
        };
        patterns.iter().any(|pattern| match pattern {
            Pattern::Exact(name) => name == tool,
            Pattern::Prefix(prefix) => tool.starts_with(prefix.as_str()),
        })
    }

    /// Edit tool names this matcher misses when it names only some of them.
    ///
    /// Only one edit tool is registered per session, and which one depends on
    /// `behavior.edit_tool` and the provider. A hook that lists `str_replace` but
    /// not `apply_patch` silently stops firing when the resolved format changes.
    /// Empty when the matcher covers every edit tool or none of them.
    pub fn missing_edit_tools(&self) -> Vec<&'static str> {
        let (covered, missing): (Vec<_>, Vec<_>) = rho_tools::EditFormat::ALL
            .iter()
            .map(|format| format.tool_name())
            .partition(|name| self.matches(name));
        if covered.is_empty() {
            Vec::new()
        } else {
            missing
        }
    }

    /// The patterns as a hooks file writes them, in its order; `None` when
    /// it matches every tool.
    pub fn patterns(&self) -> Option<Vec<String>> {
        self.patterns.as_ref().map(|patterns| {
            patterns
                .iter()
                .map(|pattern| match pattern {
                    Pattern::Exact(name) => name.clone(),
                    Pattern::Prefix(prefix) => format!("{prefix}*"),
                })
                .collect()
        })
    }

    /// Rendering used in the spawn contract and diagnostics.
    pub fn describe(&self) -> String {
        self.patterns()
            .map_or_else(|| "*".into(), |patterns| patterns.join(", "))
    }
}

fn parse_pattern(pattern: &str, canonical: &[&str]) -> Result<Pattern, ToolMatcherError> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return Err(ToolMatcherError::BlankPattern);
    }
    if let Some(kind) = ServerTools::named_by(trimmed) {
        return Err(ToolMatcherError::ServerTool {
            pattern: trimmed.to_owned(),
            kind,
        });
    }
    let Some(prefix) = trimmed.strip_suffix('*') else {
        if trimmed.contains('*') {
            return Err(ToolMatcherError::UnsupportedGlob {
                pattern: trimmed.to_owned(),
            });
        }
        if !canonical.contains(&trimmed) {
            return Err(ToolMatcherError::UnknownTool {
                pattern: trimmed.to_owned(),
            });
        }
        return Ok(Pattern::Exact(trimmed.to_owned()));
    };
    if prefix.contains('*') {
        return Err(ToolMatcherError::UnsupportedGlob {
            pattern: trimmed.to_owned(),
        });
    }
    if !canonical.iter().any(|name| name.starts_with(prefix)) {
        return Err(ToolMatcherError::UnknownTool {
            pattern: trimmed.to_owned(),
        });
    }
    Ok(Pattern::Prefix(prefix.to_owned()))
}

#[cfg(test)]
#[path = "matcher_tests.rs"]
mod tests;
