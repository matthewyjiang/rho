//! What a control action answers with: compact JSON the model reads, and the
//! same result whole as a script's `data`. The two differ in one way: a
//! `list`'s text names a worktree's `path` only where it is not the entry's
//! `workspace`, which it most often repeats.

use crate::session::command::{
    params::{
        CancelResult, ListResult, NewResult, PromptResult, ReadResult, SteerResult, Titled,
        WaitResult,
    },
    Action, News,
};
use rho_sdk::tool::ToolOutput;
use schemars::JsonSchema;
use serde_json::{json, Map, Value};

/// `action`'s `result` as the tool's output, a line after its JSON saying
/// what the caller hears of the turn, if there is one. Its data is never
/// dropped for its size, as other tools' is: a `list`'s and a `read`'s own
/// limits bound it, and a long list is what a script is for.
pub(in crate::tools) fn output(action: Action, result: Value, news: News) -> ToolOutput {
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
    if let Some(told) = told(news) {
        text.push('\n');
        text.push_str(told);
    }
    ToolOutput::text(text).with_structured_content(result)
}

/// The line that says what the caller hears of the turn its call started or
/// joined.
fn told(news: News) -> Option<&'static str> {
    match news {
        News::None => None,
        News::Started => Some("rho tells you when this turn ends or asks a question, or, if the session reports to you, when it reports, stops or asks one."),
        News::Joined => Some("The turn reads this at its next model request, unless it is cancelled, fails or is interrupted first. rho tells you when it ends, or, if the session reports to you, when it reports or stops."),
        News::JoinedUntold => Some("The turn reads this at its next model request, unless it is cancelled, fails or is interrupted first. This message adds no notice of the turn's end: call `wait` to hear of it."),
    }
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
pub(in crate::tools) fn schema() -> Value {
    fn of<T: JsonSchema>(actions: &str) -> Value {
        let mut schema = rho_tools::output_schema::<T>();
        super::schema::strip_docs(&mut schema);
        schema["title"] = json!(actions);
        schema
    }
    json!({"anyOf": [
        of::<ListResult>("list"),
        of::<NewResult>("new"),
        of::<Titled<ReadResult>>("read without an anchor"),
        of::<Titled<WaitResult>>("wait"),
        of::<Titled<PromptResult>>("prompt"),
        of::<Titled<SteerResult>>("steer"),
        of::<Titled<CancelResult>>("cancel, answer"),
    ]})
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod tests;
