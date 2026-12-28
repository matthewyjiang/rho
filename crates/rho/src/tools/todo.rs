//! Task checklists backed by host-owned session state. A call replaces the
//! whole list or changes single items of it.

use std::sync::Arc;

use rho_sdk::tool::{
    OperationKind, Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation,
    ToolMetadata, ToolOutput, ToolSecurity,
};
use serde::{Deserialize, Serialize};

#[path = "todo_change.rs"]
mod change;
#[path = "todo_state.rs"]
mod state;
use change::TodoChange;
pub(crate) use change::UpdateStatus;
#[cfg(test)]
pub(crate) use state::restated_for_tests;
pub(crate) use state::{
    is_restatement, reads_as_restatement, TodoCheckpoint, TodoState, RESTATEMENT_TITLE,
};

// Product tripwire: five times the default ten-row collapsed card budget, not a
// storage allocation. Larger projects should keep this list at milestone level.
const MAX_TODOS: usize = 50;

pub(super) fn sdk_bundle(state: TodoState) -> super::sdk_registry::StaticToolBundle {
    super::sdk_registry::StaticToolBundle::new(vec![Arc::new(TodoTool { state })])
}

/// The tool's name; ACP hosts see its calls as planning.
pub(crate) const TOOL_NAME: &str = "todo";

pub(super) struct TodoTool {
    state: TodoState,
}

impl Tool for TodoTool {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        rho_sdk::model::ToolSpec {
            name: TOOL_NAME.into(),
            description: "Track a short task checklist shown to the user. `todos` replaces the whole list; `update` and `add` change single items and keep the rest. Use for multi-step work with three or more steps, and skip trivial single-step tasks. Mark each item you are actively working on in_progress (several may run in parallel), and update the list as soon as a step finishes. Mark finished items completed; in a long list, remove old ones.".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "todos": {
                        "type": "array",
                        "description": "Complete replacement checklist, at most 50 items; use an empty list to clear it. Not with update or add",
                        "maxItems": MAX_TODOS,
                        "items": item_schema(),
                    },
                    "update": {
                        "type": "array",
                        "description": "Items to give a new status",
                        "items": {
                            "type": "object",
                            "properties": {
                                "item": {"type": "string", "minLength": 1, "description": "The item's content, or a beginning of it that no other item has"},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed", "removed"]}
                            },
                            "required": ["item", "status"],
                            "additionalProperties": false
                        }
                    },
                    "add": {
                        "type": "array",
                        "description": "New items for the end of the list",
                        "items": item_schema(),
                    }
                },
                "additionalProperties": false
            }),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([])
    }

    /// The whole list after a change of single items. A call that replaces the
    /// list returns text only: its caller has the list.
    fn output_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({
            "type": "object",
            "properties": {"todos": {"type": "array", "items": item_schema()}},
            "required": ["todos"],
            "additionalProperties": false
        }))
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let change = TodoChange::parse(invocation.into_arguments()).map_err(invalid)?;
            let output = self.state.apply(change).map_err(invalid)?;
            Ok(output.metadata(ToolMetadata::new().operation(operation())))
        })
    }
}

fn invalid(message: String) -> ToolError {
    ToolError::new(ToolErrorKind::InvalidArguments, message)
}

fn operation() -> OperationKind {
    OperationKind::Other(TOOL_NAME.into())
}

/// The whole list after a call that changed single items of it, as
/// `{"todos": [...]}`, from the call's `output`. A call that replaced the
/// list has it in its arguments.
pub(crate) fn changed_list(output: &ToolOutput) -> Option<&serde_json::Value> {
    let of_todo = output.presentation().operation_kind() == Some(&operation());
    output.structured_content().filter(|_| of_todo)
}

fn item_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "content": {"type": "string", "minLength": 1},
            "status": {"type": "string", "enum": ["pending", "in_progress", "completed"]}
        },
        "required": ["content", "status"],
        "additionalProperties": false
    })
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodoList {
    pub(crate) todos: Vec<TodoItem>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodoItem {
    pub(crate) content: String,
    pub(crate) status: TodoStatus,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

impl TodoList {
    /// The list, if it has at most [`MAX_TODOS`] items.
    fn within_limit(self) -> Result<Self, String> {
        if self.todos.len() > MAX_TODOS {
            return Err(format!(
                "todo list has {} items, limit {MAX_TODOS}",
                self.todos.len()
            ));
        }
        Ok(self)
    }

    pub(crate) fn summary(&self) -> String {
        let mut completed = 0;
        let mut in_progress = 0;
        let mut pending = 0;
        for todo in &self.todos {
            match todo.status {
                TodoStatus::Completed => completed += 1,
                TodoStatus::InProgress => in_progress += 1,
                TodoStatus::Pending => pending += 1,
            }
        }
        format!(
            "{} todos: {completed} completed, {in_progress} in progress, {pending} pending",
            self.todos.len()
        )
    }
}

#[cfg(test)]
#[path = "todo_tests.rs"]
mod tests;
