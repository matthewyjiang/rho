//! Drive the real sessions tool, retaining search handles for subsequent reads.
//!
//! `fixture sessions call <json>` makes the calls `<json>` gives, one object
//! or an array of them, one after another in one turn. In each, `$NEW`
//! stands for the session the last `new` started and `$WORKSPACE` for the
//! fixture's workspace, so a scenario can start, follow, and prompt a
//! session through the real daemon. The turn ends with `sessions calls
//! complete: <count>`.

use rho_sdk::{
    model::{Message, ModelRequest, ModelResponse},
    ProviderError,
};
use serde_json::json;

use super::{completed, completed_tool_call, tool_result, user_text};

pub(super) fn intercept(
    prompt: &str,
    request: &ModelRequest<'_>,
) -> Option<Result<ModelResponse, ProviderError>> {
    if let Some(response) = calls(prompt, request) {
        return Some(response);
    }
    let action = prompt.strip_prefix("fixture sessions ")?;
    let (id, arguments) = match action {
        "search" => (
            "fixture-sessions-search",
            json!({"action": "search", "query": "quartz"}),
        ),
        "empty" => (
            "fixture-sessions-empty",
            json!({"action": "search", "query": "absentneedle"}),
        ),
        "error" => (
            "fixture-sessions-error",
            json!({"action": "search", "query": " "}),
        ),
        "current" => (
            "fixture-sessions-current",
            json!({"action": "search", "query": "search complete", "scope": "current"}),
        ),
        "read" | "read partial" => {
            let id = if action == "read" {
                "fixture-sessions-read"
            } else {
                "fixture-sessions-read-partial"
            };
            if tool_result(request, id).is_some() {
                return Some(completed(format!("sessions {action} complete")));
            }
            let search = request.messages.iter().rev().find_map(|message| {
                let Message::ToolResult(result) = message else {
                    return None;
                };
                (result.id == "fixture-sessions-search")
                    .then(|| serde_json::from_str::<serde_json::Value>(&result.content).ok())
                    .flatten()
            });
            let Some(search) = search else {
                return Some(completed("sessions fixture missing search result"));
            };
            (
                id,
                json!({
                    "action": "read",
                    "session": search["sessions"][0]["session"],
                    "anchor": search["sessions"][0]["excerpts"][0]["anchor"],
                    "chars": if action == "read partial" { 16 } else { 4096 },
                }),
            )
        }
        _ => return None,
    };
    Some(if tool_result(request, id).is_some() {
        completed(format!("sessions {action} complete"))
    } else {
        completed_tool_call(id, "sessions", arguments)
    })
}

/// What starts a batch of sessions calls: a JSON object or array of them.
const CALLS: &str = "fixture sessions call ";

/// How a peer turn's end reaches the session, as a turn of its own or
/// steered into the running one (`app::peer_sessions`).
const NOTIFICATION: &str = "[session notification]";

/// How a batch's turn ends, followed by how many calls it made.
const COMPLETE: &str = "sessions calls complete: ";

/// How a turn for a notification that arrived after its batch completed
/// ends.
const NOTICED: &str = "sessions notification seen";

/// `fixture sessions call <json>`: calls the real sessions tool with each
/// object of `<json>` in turn, one call per step, then completes. `$NEW` in
/// a call becomes the id the batch's last `new` returned, and `$WORKSPACE`
/// the fixture workspace (`RHO_TUI_FIXTURE_WORKSPACE`). A session
/// notification arriving mid-batch does not end it: the batch is found by
/// its prompt, and its calls by ids that prompt's position makes unique.
/// One arriving once the batch completed gets [`NOTICED`], so a wake turn
/// the daemon starts for it cannot pass for the batch completing.
fn calls(prompt: &str, request: &ModelRequest<'_>) -> Option<Result<ModelResponse, ProviderError>> {
    if !prompt.starts_with(CALLS) && !prompt.starts_with(NOTIFICATION) {
        return None;
    }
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
        Err(error) => return Some(completed(format!("sessions calls invalid: {error}"))),
    };
    let after = &request.messages[at + 1..];
    let completed_before = after
        .iter()
        .any(|message| assistant_text(message).is_some_and(|text| text.starts_with(COMPLETE)));
    if completed_before {
        return Some(completed(NOTICED.to_owned()));
    }
    let workspace = std::env::var(super::release::WORKSPACE_ENV).unwrap_or_default();
    let mut new_session = String::new();
    for (ix, call) in batch.iter().enumerate() {
        let id = format!("fixture-sessions-call-{at}-{ix}");
        let Some(result) = after.iter().find_map(|message| match message {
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
        }) else {
            let mut call = call.clone();
            substitute(
                &mut call,
                &[("$NEW", &new_session), ("$WORKSPACE", &workspace)],
            );
            return Some(completed_tool_call(&id, "sessions", call));
        };
        if call["action"] == "new" {
            // The result is JSON, perhaps followed by a line of prose.
            let json = serde_json::Deserializer::from_str(&result.content)
                .into_iter::<serde_json::Value>()
                .next();
            if let Some(session) =
                json.and_then(|json| Some(json.ok()?["session"].as_str()?.to_owned()))
            {
                new_session = session;
            }
        }
    }
    Some(completed(format!("{COMPLETE}{}", batch.len())))
}

/// Replaces each `(placeholder, value)` in every string of `value`.
fn substitute(value: &mut serde_json::Value, placeholders: &[(&str, &str)]) {
    match value {
        serde_json::Value::String(text) => {
            for (placeholder, replacement) in placeholders {
                *text = text.replace(placeholder, replacement);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                substitute(item, placeholders);
            }
        }
        serde_json::Value::Object(fields) => {
            for field in fields.values_mut() {
                substitute(field, placeholders);
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
}

fn assistant_text(message: &Message) -> Option<String> {
    use rho_sdk::model::ContentBlock;
    let content = message.completed_assistant_content()?;
    Some(
        content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text(text) => Some(text.as_str()),
                ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
            })
            .collect(),
    )
}
