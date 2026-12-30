//! One live inventory for script execution, discovery, and model advertisement.

use std::sync::{Arc, RwLock};

use rho_sdk::{
    tool::{Tool, ToolContext, ToolError, ToolErrorKind, ToolVisibility},
    ToolHost,
};
use serde::Serialize;

use crate::config::CodemodeMode;

use super::{
    search::search_entries,
    tool::CodeModeTool,
    tool_search::{ToolSearchHit, ToolSearchTool, TOOL_SEARCH_NAME},
    CODEMODE_TOOL_NAME,
};

/// The full contract script `describe_tool` returns. `tool_search` and script
/// discovery send only compact summaries of it.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ToolCatalogEntry {
    pub name: String,
    pub description: String,
    /// The complete schema of arguments accepted by the tool.
    pub parameters: serde_json::Value,
    /// The schema of a successful call's `data`, or `None` for text-only
    /// tools. The shared `{is_error, content, data}` envelope is documented
    /// once in the `codemode` tool description instead of per entry.
    pub returns: Option<serde_json::Value>,
}

/// Whether a tool is declared to the model, or reached only through
/// `codemode`. Owners choose this per bundle; codemode never infers it from
/// the tool name. The tools list then changes only with the mode, so the
/// provider's prompt cache survives a session's searches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextExposure {
    /// Declared directly while `[codemode] mode` is `on`.
    Direct,
    /// Declared in every mode: `ui`, which the model then uses without a
    /// script.
    Kept,
    /// As [`Self::Kept`], and no script can call it: what the bot does in
    /// front of people, such as `message_channel`, each by a call of its own.
    Alone,
    /// Never declared: scripts discover and call it, and top-level
    /// `tool_search` returns its schema. Large generated catalogs, such as
    /// MCP tools, and rarely used built-ins use this so they cost no
    /// context up front.
    Hidden,
}

impl ContextExposure {
    /// Whether a tool with this exposure is declared in `mode`.
    fn declared_in(self, mode: CodemodeMode) -> bool {
        match self {
            Self::Direct => mode == CodemodeMode::On,
            Self::Kept | Self::Alone => true,
            Self::Hidden => false,
        }
    }
}

/// One script-callable inventory entry as the owning registry publishes it.
#[derive(Clone)]
pub(crate) struct ScriptTool {
    tool: Arc<dyn Tool>,
    name: String,
    exposure: ContextExposure,
}

impl ScriptTool {
    pub(crate) fn new(name: String, tool: Arc<dyn Tool>, exposure: ContextExposure) -> Self {
        Self {
            tool,
            name,
            exposure,
        }
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    // Definitions can refresh independently of the app inventory. A bridge
    // freezes descriptions and schemas only on its first discovery request.
    pub(super) fn catalog_entry(&self) -> ToolCatalogEntry {
        let spec = self.tool.spec();
        ToolCatalogEntry {
            name: spec.name,
            description: spec.description,
            parameters: spec.input_schema,
            returns: self.tool.output_schema(),
        }
    }
}

/// Whether the session may have the tool of a name right now.
type Limit = Box<dyn Fn(&str) -> bool + Send + Sync>;

#[derive(Default)]
struct SurfaceState {
    tools: Vec<ScriptTool>,
    mode: CodemodeMode,
    /// `None` if the session always may have all of them.
    limit: Option<Limit>,
}

impl SurfaceState {
    fn allows(&self, tool: &ScriptTool) -> bool {
        self.limit.as_ref().is_none_or(|allows| allows(&tool.name))
    }
}

/// Owns the script-callable siblings. Each script snapshots callable handles;
/// discovery freezes their contracts on first use. Orchestration stays outside.
#[derive(Default)]
pub(crate) struct CodeModeSurface {
    state: RwLock<SurfaceState>,
}

impl CodeModeSurface {
    pub(crate) fn orchestration_tools(self: &Arc<Self>) -> [Arc<dyn Tool>; 2] {
        [
            Arc::new(CodeModeTool::new(self.clone())),
            Arc::new(ToolSearchTool::new(self.clone())),
        ]
    }

    /// Publishes direct siblings; tests use it in place of a registry.
    #[cfg(test)]
    pub(crate) fn sync(&self, tools: &[Arc<dyn Tool>]) {
        self.sync_entries(
            tools.iter().map(|tool| {
                ScriptTool::new(tool.spec().name, tool.clone(), ContextExposure::Direct)
            }),
        );
    }

    pub(crate) fn sync_entries(&self, tools: impl IntoIterator<Item = ScriptTool>) {
        let mut siblings: Vec<_> = tools
            .into_iter()
            .filter(|sibling| !is_orchestration_tool(&sibling.name))
            .collect();
        siblings.sort_by(|a, b| a.name.cmp(&b.name));
        self.state.write().expect("codemode surface").tools = siblings;
    }

    pub(super) fn snapshot(
        &self,
        context: &ToolContext,
    ) -> Result<(ToolHost, Vec<ScriptTool>), ToolError> {
        let state = self.state.read().expect("codemode surface");
        let callable = state.tools.iter();
        let callable = callable
            .filter(|sibling| sibling.exposure != ContextExposure::Alone && state.allows(sibling));
        let callable: Vec<_> = callable.cloned().collect();
        let host = callable
            .iter()
            .fold(ToolHost::child_builder(context), |builder, sibling| {
                builder.tool_shared(sibling.tool.clone())
            })
            .max_parallel_tools(crate::sdk_config::parallel_tool_limit())
            .build()
            .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
        Ok((host, callable))
    }

    /// Top-level search: the best `limit` matches for `query`, with full
    /// schemas. It changes nothing; the model calls a hit through a script.
    pub(crate) fn search(&self, query: &str, limit: usize) -> Vec<ToolSearchHit> {
        let state = self.state.read().expect("codemode surface");
        // Search needs argument schemas, not return contracts. In particular,
        // do not generate every sibling's output schema to answer a search.
        // A declared tool's schema is already in context.
        let entries: Vec<_> = state
            .tools
            .iter()
            .filter(|sibling| !sibling.exposure.declared_in(state.mode) && state.allows(sibling))
            .map(|sibling| {
                let spec = sibling.tool.spec();
                ToolCatalogEntry {
                    name: spec.name,
                    description: spec.description,
                    parameters: spec.input_schema,
                    returns: None,
                }
            })
            .collect();
        search_entries(&entries, query, limit)
            .into_iter()
            .map(ToolSearchHit::from)
            .collect()
    }

    pub(crate) fn mode(&self) -> CodemodeMode {
        self.state.read().expect("codemode surface").mode
    }

    pub(crate) fn set_mode(&self, mode: CodemodeMode) {
        self.state.write().expect("codemode surface").mode = mode;
    }

    /// Keeps the tools whose name `allows` refuses from the model, its
    /// searches and its scripts. It is asked anew for each request, search
    /// and script.
    pub(crate) fn limit_to(&self, allows: impl Fn(&str) -> bool + Send + Sync + 'static) {
        self.state.write().expect("codemode surface").limit = Some(Box::new(allows));
    }
}

pub(super) fn is_orchestration_tool(name: &str) -> bool {
    matches!(name, CODEMODE_TOOL_NAME | TOOL_SEARCH_NAME)
}

impl ToolVisibility for CodeModeSurface {
    fn is_advertised(&self, name: &str) -> bool {
        if is_orchestration_tool(name) {
            return true;
        }
        let state = self.state.read().expect("codemode surface");
        state
            .tools
            .binary_search_by(|sibling| sibling.name.as_str().cmp(name))
            .is_ok_and(|index| {
                let tool = &state.tools[index];
                tool.exposure.declared_in(state.mode) && state.allows(tool)
            })
    }
}
