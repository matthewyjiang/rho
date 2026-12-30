//! Model-side discovery of the tools that are not declared: each hit
//! carries its full argument schema, and the model calls it through
//! `codemode`. Searching never changes the declared tools, so the provider's
//! prompt cache survives it.

use std::sync::Arc;

use rho_sdk::model::ToolSpec;
use rho_sdk::tool::{Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::exposure::{CodeModeSurface, ToolCatalogEntry};

pub(crate) const TOOL_SEARCH_NAME: &str = "tool_search";

/// Hits per search when the model gives no limit. One hit with its schema
/// runs to about 230 tokens (the median of rho's 24 default tools as hits,
/// o200k, Dec 2026), and searches mostly name one tool.
const DEFAULT_LIMIT: usize = 5;

#[derive(Deserialize)]
struct Args {
    query: String,
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    DEFAULT_LIMIT
}

/// One `tool_search` hit, as both model text and structured data.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ToolSearchHit {
    name: String,
    description: String,
    /// The tool's complete argument schema.
    parameters: Value,
}

impl From<&ToolCatalogEntry> for ToolSearchHit {
    fn from(entry: &ToolCatalogEntry) -> Self {
        Self {
            name: entry.name.clone(),
            description: entry.description.clone(),
            parameters: entry.parameters.clone(),
        }
    }
}

pub(super) struct ToolSearchTool {
    surface: Arc<CodeModeSurface>,
}

impl ToolSearchTool {
    pub(super) fn new(surface: Arc<CodeModeSurface>) -> Self {
        Self { surface }
    }
}

impl Tool for ToolSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: TOOL_SEARCH_NAME.into(),
            description: "Find tools that are not declared, such as MCP tools and those under \"More tools\", and return their names, descriptions and full argument schemas. Call a hit through `codemode` with `call_tool(name, args)`. Ranks names, descriptions and parameter names by keyword (any word matches; a name match counts most).".into(),
            input_schema: json!({"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "default": DEFAULT_LIMIT}}, "required": ["query"], "additionalProperties": false}),
        }
    }

    fn output_schema(&self) -> Option<Value> {
        Some(rho_tools::output_schema::<Vec<ToolSearchHit>>())
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            if context.cancellation().is_cancelled() {
                return Err(ToolError::cancelled());
            }
            let args: Args =
                serde_json::from_value(invocation.arguments().clone()).map_err(|error| {
                    ToolError::new(ToolErrorKind::InvalidArguments, error.to_string())
                })?;
            let hits = self.surface.search(&args.query, args.limit);
            // A bare `[]` reads as "this server is not connected", so a miss
            // says how to browse the catalog instead. `data` stays `[]`.
            let text = if hits.is_empty() {
                format!(
                    "no tools matched {:?}; call `list_tools()` in a codemode script to browse every script-callable tool.",
                    args.query,
                )
            } else {
                format!(
                    "call these through `codemode` with `call_tool(name, args)`:\n{}",
                    serde_json::to_string(&hits).expect("serializable hits"),
                )
            };
            rho_tools::Rendered::new(text, hits)
                .limit_data(rho_tools::DEFAULT_MAX_OUTPUT_BYTES)?
                .into_tool_output(Default::default())
        })
    }
}
