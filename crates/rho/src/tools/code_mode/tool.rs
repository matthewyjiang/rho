//! The model-facing Starlark tool. Scripts run off the async event-draining task.

use std::sync::Arc;

use rho_sdk::model::ToolSpec;
use rho_sdk::tool::{Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation};
use serde::Deserialize;
use serde_json::json;

use super::bridge::{ToolHostBridge, CODEMODE_TOOL_NAME};
use super::engine::{evaluate_code_mode, format_engine_output, EngineLimits, EngineOutput};
use super::exposure::CodeModeSurface;

/// Model-facing contract. Batching guidance lives here and in the system
/// prompt so models fan out independent calls instead of issuing them in turn.
const DESCRIPTION: &str = "\
Run a Starlark (Python-like) script that calls other tools. Only its `print()` lines and then \
the global `result` (as JSON) reach you, so use it to batch independent calls, chain dependent \
ones and filter large results.
Example:
for r in call_tools([(\"read_file\", {\"path\": \"a.rs\"}), (\"grep\", {\"pattern\": \"todo\"})]):
    print(r[\"content\"])
- `call_tools([(name, args), ...])` runs calls concurrently and returns results in order; \
`call_tool(name, args)` runs one. Use the names `list_tools()` returns, such as `bash` and \
`read_file`, even if a tool is declared to you under a longer name like `mcp__x__y_bash`. \
MCP tools, which are never declared to you, keep their full `mcp__<server>__<tool>` name. There \
is no `tools` namespace.
- A result is a dictionary with `\"is_error\"`, `\"content\"` (the text you would see) and \
`\"data\"` (the structured value, or None). Use bracket indexing, and check `\"is_error\"` \
before using a result: a call whose tool fails returns True there and the script goes on.
- A denied or cancelled call, a question the user declined, an unknown tool name and a \
script error stop the script; in \
`call_tools`, a denied call or unknown name is an `is_error` result instead. What the script \
printed and the images its calls returned still reach you.
- `list_tools()` and `search_tools(query)` return `[{name, description}]`; `describe_tool(name)` \
adds the `parameters` and `returns` schemas. They cover every tool, declared or not, and a \
script can call any tool it finds.
- Starlark has `def`, `for`, `if`, comprehensions and f-strings, but no `while`, `try`, imports \
or exceptions: loop with `for _ in range(N):` and `break`. At most 64 calls per script.
- Calls keep your permissions and pause for approvals. A script gets no process exit \
notifications: poll a process result's `[\"data\"][\"next_cursor\"]` until \
`[\"data\"][\"state\"]` is no longer running or starting.";

#[derive(Deserialize)]
struct Args {
    script: String,
}

pub(super) struct CodeModeTool {
    surface: Arc<CodeModeSurface>,
}

impl CodeModeTool {
    pub(super) fn new(surface: Arc<CodeModeSurface>) -> Self {
        Self { surface }
    }
}

impl Tool for CodeModeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: CODEMODE_TOOL_NAME.into(),
            description: DESCRIPTION.into(),
            input_schema: json!({"type": "object", "properties": {"script": {"type": "string", "description": "Starlark source."}}, "required": ["script"], "additionalProperties": false}),
        }
    }

    fn output_schema(&self) -> Option<serde_json::Value> {
        Some(rho_tools::output_schema::<EngineOutput>())
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            if context.cancellation().is_cancelled() {
                return Err(ToolError::cancelled());
            }
            let Args { script } =
                serde_json::from_value(invocation.arguments().clone()).map_err(|error| {
                    ToolError::new(ToolErrorKind::InvalidArguments, error.to_string())
                })?;
            let bridge = Arc::new(ToolHostBridge::new(self.surface.clone(), context.clone())?);
            let script_bridge = bridge.clone();
            let script_thread = tokio::task::spawn_blocking(move || {
                evaluate_code_mode(&script, script_bridge, EngineLimits::default())
            });
            // Evaluator ticks and native waits observe parent cancellation too, so a
            // cancelled script ends by itself. Its call does not wait for that: the
            // SDK takes a cancelled call's own result only if it is ready at once.
            let evaluation = tokio::select! {
                biased;
                () = context.cancellation().cancelled() => return Err(bridge.cancelled()),
                evaluation = script_thread => evaluation,
            };
            let evaluation = evaluation
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            let (return_value, error) = match evaluation.result {
                Ok(value) => (value, None),
                Err(error) => (serde_json::Value::Null, Some(format!("{error:#}"))),
            };
            let output = EngineOutput {
                return_value,
                prints: evaluation.prints,
                calls: bridge.started_calls().await,
                error,
            };
            let failed = output.error.is_some();
            let failures = bridge.failures().await;
            let failures = failures.as_deref();
            let limit = rho_tools::DEFAULT_MAX_OUTPUT_BYTES;
            let asked = rho_tools::json_len(&output)
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            let rendered = if asked > limit {
                let notice = format!(
                    "[structured data truncated: max_output_bytes {limit}, received {asked} bytes]"
                );
                // Reserve the omission notice before formatting, so trimming
                // prints never cuts the failure diagnostic off the end.
                let text = format_engine_output(&output, failures, limit - notice.len() - 1);
                rho_tools::Rendered::text_only(format!("{notice}\n{text}"))
            } else {
                rho_tools::Rendered::new(format_engine_output(&output, failures, limit), output)
            };
            let (shown, images) = bridge.take_shown().await;
            rendered
                .failed_if(failed)
                .into_tool_output(shown)
                .map(|output| output.with_images(images))
        })
    }
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
