//! What a control action answers with: compact JSON the model reads, and the
//! same result whole as a script's `data`. The two differ in one way: a
//! `list`'s text names a worktree's `path` only where it is not the entry's
//! `workspace`, which it most often repeats.

use rho_sdk::tool::ToolOutput;
use schemars::JsonSchema;
use serde_json::{json, Map, Value};

use crate::app::session_control::{
    Action, CancelResult, ListResult, NewResult, ReadResult, SteerResult, Titled, WaitResult,
};

/// `action`'s `result` as the tool's output, `told` the line that follows
/// its JSON, if any. Its data is never dropped for its size, as other tools'
/// is: a `list`'s and a `read`'s own limits bound it, and a long list is
/// what a script is for.
pub(super) fn output(action: Action, result: Value, told: Option<&str>) -> ToolOutput {
    let mut text = match action {
        Action::List => {
            let mut shown = result.clone();
            for (workspace, worktree) in worktrees(&mut shown) {
                if worktree.get("path") == Some(&workspace) {
                    worktree.remove("path");
                }
            }
            shown.to_string()
        }
        _ => result.to_string(),
    };
    if let Some(told) = told {
        text.push('\n');
        text.push_str(told);
    }
    ToolOutput::text(text).with_structured_content(result)
}

/// The list a `list` call's result `content` holds, each worktree's `path`
/// back in place.
pub(crate) fn listed(content: &str) -> Option<ListResult> {
    let mut list: Value = super::result(content)?;
    for (workspace, worktree) in worktrees(&mut list) {
        worktree.entry("path").or_insert(workspace);
    }
    serde_json::from_value(list).ok()
}

/// The entries of `list` that work in a worktree: their `workspace` and
/// their `worktree`.
fn worktrees(list: &mut Value) -> impl Iterator<Item = (Value, &mut Map<String, Value>)> {
    let entries = list.get_mut("sessions").and_then(Value::as_array_mut);
    entries.into_iter().flatten().filter_map(|entry| {
        let workspace = entry.get("workspace")?.clone();
        Some((workspace, entry.get_mut("worktree")?.as_object_mut()?))
    })
}

/// The schema of the data, one shape for each kind of answer, titled with
/// the actions that give it.
pub(super) fn schema() -> Value {
    fn of<T: JsonSchema>(actions: &str) -> Value {
        let mut schema = rho_tools::output_schema::<T>();
        super::control::strip_docs(&mut schema);
        schema["title"] = json!(actions);
        schema
    }
    json!({"anyOf": [
        of::<ListResult>("list"),
        of::<NewResult>("new"),
        of::<Titled<ReadResult>>("read without an anchor"),
        of::<Titled<WaitResult>>("wait"),
        of::<Titled<SteerResult>>("steer"),
        of::<Titled<CancelResult>>("prompt, cancel, answer"),
    ]})
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod tests;
