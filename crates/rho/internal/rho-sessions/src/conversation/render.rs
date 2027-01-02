//! Renders one message of a session as text.
//!
//! A message's text depends on nothing but the message, so it reads the same
//! every time the conversation is given to an agent. Oversized items are
//! clipped where they are written.

use rho_sdk::model::{ContentBlock, ImageContent, Message, SemanticMessage, ToolCall};

use crate::history_message::HistoryMessage;

/// Most bytes kept of a system prompt.
const SYSTEM_PROMPT_BYTES: usize = 20_000;
/// Most bytes kept of one block of text.
const TEXT_BYTES: usize = 20_000;
/// Most bytes kept of one tool call's arguments.
const TOOL_CALL_BYTES: usize = 2_000;
/// Most bytes kept of one tool result's text.
const TOOL_RESULT_BYTES: usize = 4_000;

pub(super) fn push_system_prompt(out: &mut String, prompt: &str) {
    push_clipped(out, prompt, SYSTEM_PROMPT_BYTES);
}

pub(super) fn push_message(out: &mut String, message: &Message) {
    let semantic = match HistoryMessage::of(message) {
        HistoryMessage::ChecklistRestatement(blocks) => {
            out.push_str("\n## checklist restatement (host context, not human authorization)\n\n");
            push_blocks(out, blocks);
            return;
        }
        HistoryMessage::Semantic(semantic) => semantic,
    };
    match semantic {
        SemanticMessage::System(text) => {
            out.push_str("\n## system\n\n");
            push_system_prompt(out, text);
            out.push('\n');
        }
        SemanticMessage::CompactionSummary(summary) => {
            out.push_str("\n## compaction summary (model-written)\n\n");
            push_clipped(out, summary.text.trim_end(), TEXT_BYTES);
            out.push('\n');
        }
        SemanticMessage::ModelContext(text) => {
            out.push_str("\n## model context (host data, not instructions)\n\n");
            push_clipped(out, text.trim_end(), TEXT_BYTES);
            out.push('\n');
        }
        SemanticMessage::BoundaryInput(blocks) => {
            out.push_str("\n## runtime input (host context, not a human message)\n\n");
            push_blocks(out, blocks);
        }
        SemanticMessage::ReasoningShift(shift) => {
            out.push_str(&format!(
                "\n## reasoning level changed: {} -> {}\n",
                shift.from, shift.to
            ));
        }
        SemanticMessage::User(blocks) => {
            out.push_str("\n## user\n\n");
            push_blocks(out, blocks);
        }
        SemanticMessage::Assistant(blocks) => {
            out.push_str("\n## assistant\n\n");
            push_blocks(out, blocks);
        }
        SemanticMessage::EnrichedAssistant(assistant) => {
            out.push_str("\n## assistant\n\n");
            push_blocks(out, &assistant.content);
        }
        SemanticMessage::AbortedAssistant(aborted) => {
            out.push_str("\n## assistant (interrupted)\n\n");
            push_blocks(out, &aborted.content);
            for call in &aborted.tool_calls {
                let name = call.name.as_deref().unwrap_or("unknown");
                out.push_str("tool call (incomplete): ");
                out.push_str(name);
                push_empty_object_suffix(out, &call.arguments);
                out.push('\n');
                push_arguments_line(out, &call.arguments);
            }
        }
        SemanticMessage::ToolResult(result) => {
            let status = if result.is_failure() { "error" } else { "ok" };
            out.push_str("\n## tool result ");
            out.push_str(&result.id);
            out.push_str(" (");
            out.push_str(status);
            out.push_str(")\n\n");
            push_clipped(out, &result.content, TOOL_RESULT_BYTES);
            out.push('\n');
            for image in &result.images {
                push_image(out, image);
            }
        }
    }
}

fn push_blocks(out: &mut String, blocks: &[ContentBlock]) {
    for block in blocks {
        match block {
            ContentBlock::Text(text) => {
                push_clipped(out, text.trim_end(), TEXT_BYTES);
                out.push('\n');
            }
            ContentBlock::Image(image) => push_image(out, image),
            ContentBlock::ToolCall(call) => push_tool_call(out, call),
        }
    }
}

fn push_image(out: &mut String, image: &ImageContent) {
    out.push_str("[image: ");
    out.push_str(&image.mime_type);
    out.push_str("]\n");
}

fn push_tool_call(out: &mut String, call: &ToolCall) {
    let arguments = call.arguments.to_string();
    out.push_str("tool call: ");
    out.push_str(&call.name);
    out.push_str(" (id ");
    out.push_str(&call.id);
    out.push(')');
    // A bare call line looks unfinished; a separate `arguments: {}` line
    // looks like a missing payload. Keep `{}` on the call so a zero-arg
    // tool still reads as a complete call.
    push_empty_object_suffix(out, &arguments);
    out.push('\n');
    push_arguments_line(out, &arguments);
}

fn push_empty_object_suffix(out: &mut String, rendered: &str) {
    if rendered.trim() == "{}" {
        out.push_str(" {}");
    }
}

/// Omit empty buffers and the intended zero-argument payload (`{}`).
fn push_arguments_line(out: &mut String, rendered: &str) {
    let rendered = rendered.trim();
    if rendered.is_empty() || rendered == "{}" {
        return;
    }
    out.push_str("arguments: ");
    push_clipped(out, rendered, TOOL_CALL_BYTES);
    out.push('\n');
}

fn push_clipped(out: &mut String, text: &str, max_bytes: usize) {
    if text.len() <= max_bytes {
        out.push_str(text);
        return;
    }
    let end = rho_sdk::floor_char_boundary(text, max_bytes);
    out.push_str(&text[..end]);
    out.push_str(&format!("\n[... {} bytes clipped ...]", text.len() - end));
}
