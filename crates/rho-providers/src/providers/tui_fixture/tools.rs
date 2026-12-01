//! `fixture tools call <json>`: makes the calls `<json>` gives, one object
//! `{"tool": <name>, "arguments": {...}}` or an array of them, one after
//! another in one turn, through whatever tools the session has. The turn
//! ends with `tools calls complete: <count>: <first line of the last
//! result>`, so a scenario can wait on what the last tool said.

use rho_sdk::{
    model::{Message, ModelRequest, ModelResponse},
    ProviderError,
};

use super::{completed, completed_tool_call, user_text};

const CALLS: &str = "fixture tools call ";

pub(super) fn intercept(
    prompt: &str,
    request: &ModelRequest<'_>,
) -> Option<Result<ModelResponse, ProviderError>> {
    if !prompt.starts_with(CALLS) {
        return None;
    }
    // The batch's prompt, whose position makes its call ids unique.
    let (at, batch) = request
        .messages
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, message)| {
            let text = user_text(message)?;
            Some((at, text.strip_prefix(CALLS)?.to_owned()))
        })?;
    let batch = match serde_json::from_str(&batch) {
        Ok(serde_json::Value::Array(calls)) => calls,
        Ok(call) => vec![call],
        Err(error) => return Some(completed(format!("tools calls invalid: {error}"))),
    };
    let after = &request.messages[at + 1..];
    let mut last = String::new();
    for (ix, call) in batch.iter().enumerate() {
        let id = format!("fixture-tools-call-{at}-{ix}");
        let result = after.iter().find_map(|message| match message {
            Message::ToolResult(result) => (result.id == id).then_some(result),
            Message::System(_)
            | Message::User(_)
            | Message::Assistant(_)
            | Message::EnrichedAssistant(_)
            | Message::AbortedAssistant(_)
            | Message::CompactionSummary(_)
            | Message::ModelContext(_)
            | Message::BoundaryInput(_)
            | Message::ReasoningShift(_) => None,
        });
        let Some(result) = result else {
            let Some(tool) = call["tool"].as_str() else {
                return Some(completed(format!(
                    "tools calls invalid: call {ix} names no tool"
                )));
            };
            return Some(completed_tool_call(&id, tool, call["arguments"].clone()));
        };
        last = result.content.lines().next().unwrap_or_default().to_owned();
    }
    Some(completed(format!(
        "tools calls complete: {}: {last}",
        batch.len()
    )))
}
