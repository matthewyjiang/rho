//! Pair late tool results for providers that require adjacency.
//!
//! OpenAI Responses accepts a `function_call_output` later in the conversation.
//! Anthropic, Gemini, and chat-completions require each tool result to follow
//! its assistant call immediately. When a result is delayed, insert a
//! placeholder beside the call and rewrite the real result as user text.
//! Tool images then move to user messages after their result run (see
//! [`super::tool_images`]).

use std::collections::{BTreeMap, BTreeSet};

use super::shared_content::{UserContent, WireEntry};
use super::tool_images::{defer_tool_result_images, tool_images};
use crate::model::{ContentBlock, Message, ToolResult};

const LATE_PLACEHOLDER: &str = "result delivered later in this conversation";

/// Returns history where every completed assistant tool call is followed by an
/// adjacent `ToolResult`, rewriting delayed results into user text. Tool images
/// are entries of their own; converters must not send them from the result.
pub(crate) fn normalize_late_tool_results(messages: &[Message]) -> Vec<WireEntry<'_>> {
    let mut out = Vec::with_capacity(messages.len());
    let mut late_names = BTreeMap::<String, String>::new();
    let mut index = 0;
    while index < messages.len() {
        if let Message::ToolResult(result) = &messages[index] {
            if let Some(name) = late_names.remove(&result.id) {
                let text = late_result_text(&result.id, &name, &result.content);
                out.push(WireEntry::User(UserContent::Blocks(
                    vec![ContentBlock::Text(text)].into(),
                )));
                out.extend(tool_images(result).map(WireEntry::User));
                index += 1;
                continue;
            }
        }

        let calls = assistant_tool_calls(&messages[index]);
        out.push(WireEntry::from(&messages[index]));
        index += 1;
        if calls.is_empty() {
            continue;
        }

        let mut adjacent_ids = BTreeSet::new();
        while index < messages.len() {
            let Message::ToolResult(result) = &messages[index] else {
                break;
            };
            if late_names.contains_key(&result.id) {
                break;
            }
            adjacent_ids.insert(result.id.as_str());
            out.push(WireEntry::from(&messages[index]));
            index += 1;
        }

        for (id, name) in calls {
            if adjacent_ids.contains(id) {
                continue;
            }
            out.push(WireEntry::ToolResult(
                ToolResult::succeeded(id, LATE_PLACEHOLDER).into(),
            ));
            late_names.insert(id.to_owned(), name.to_owned());
        }
    }

    defer_tool_result_images(out)
}

fn assistant_tool_calls(message: &Message) -> Vec<(&str, &str)> {
    let blocks = match message {
        Message::Assistant(blocks) => blocks.as_ref(),
        Message::EnrichedAssistant(message) => message.content.as_slice(),
        Message::System(_)
        | Message::User(_)
        | Message::CompactionSummary(_)
        | Message::ModelContext(_)
        | Message::BoundaryInput(_)
        | Message::AbortedAssistant(_)
        | Message::ToolResult(_)
        | Message::ReasoningShift(_) => return Vec::new(),
    };
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call) => Some((call.id.as_str(), call.name.as_str())),
            ContentBlock::Text(_) | ContentBlock::Image(_) => None,
        })
        .collect()
}

fn late_result_text(id: &str, name: &str, content: &str) -> String {
    format!("Result for tool call {id} ({name}): {content}")
}

#[cfg(test)]
#[path = "late_tool_results_tests.rs"]
mod tests;
