//! OpenAI Responses protocol boundary.

#[cfg(test)]
pub(crate) use super::openai_shared::convert::codex_input_items;
#[cfg(test)]
pub(crate) use super::openai_shared::stream::extract_sse_text;

pub(crate) use super::openai_shared::{
    codex_sse::{
        collect_codex_sse_response, expired, handle_codex_sse_line, handle_codex_sse_value,
        is_codex_turn_complete, public_incomplete_message, CodexSseResponse, CodexSseState,
        CodexTransport, REASONING_DEADLINE_EXCEEDED, RESPONSE_INCOMPLETE,
    },
    compact::{
        output_item_replay_scope, parse_compact_response, replacement_from_compact_output,
        retained_system_and_recent_user_messages, retained_system_messages, CompactUserRetention,
        COMPACTION_OUTPUT_ITEM_KIND, RETAINED_USER_MESSAGE_TOKEN_BUDGET,
    },
    convert::{
        codex_assistant_items, codex_input_items_for_target, codex_reasoning_param,
        lower_codex_history_message, to_responses_lite_tool, to_responses_tool, ToolAsync,
        ToolStrictness,
    },
    responses_body::{InputItem, ResponsesBody},
};
