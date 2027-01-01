use rho_sdk::model::ModelStopReason;

use crate::model::{ModelError, ModelEvent, ModelResponse, ProviderReportedErrorKind};
use crate::protocol::openai_chat::{ChatReasoning, ChatReasoningField};

use super::{
    content_chunks::{content_parts, ContentPart},
    convert::{emit_chat_reasoning_context, finalize_chat_assistant, ChatAssistantFinish},
    stream_error::{error_fields, provider_reported_kind},
    tool_calls::{ChatToolCallPolicy, RawChatToolCall},
    usage::{
        extract_raw_usage, resolve_generation_output_tokens, GenerationTokenContext,
        HiddenReasoningRisk, RawUsage,
    },
};

#[cfg(test)]
use super::convert::{extract_response_text, ResponsesResponse};

const MAX_STREAM_BLOCK_INDEX: usize = 4096;

/// Accumulates one chat-completions stream into a model response.
///
/// Hosts differ in how they send assistant output: text and reasoning arrive
/// as deltas, tool calls arrive as indexed fragments, and some hosts repeat a
/// completed message snapshot on the final chunk. Feed every SSE line to
/// `handle_line`, then call `into_finish` once to normalize the accumulated
/// state without emitting side effects.
///
/// Reasoning deltas (Qwen/DeepSeek-style `reasoning_content`, Groq-style
/// `reasoning`, or Mistral-style `thinking` content chunks) are retained and
/// replayed to later turns as provider context that remembers the field they
/// streamed in. History conversion only replays that context to the exact
/// model that produced it, under the same field. Thinking chunks replay as
/// `reasoning_content`; a dialect whose host rejects that rewrites the field
/// in `OpenAiCompatibleDialect::normalize_messages`.
///
/// Usage is not forwarded per chunk: hosts restate usage as running or final
/// snapshots (sometimes on several chunks, with non-monotonic input totals),
/// so `finish` publishes one merged snapshot and one throughput carrier after
/// the stream ends.
pub(crate) struct ChatStreamAccumulator {
    text: String,
    reasoning: ChatReasoning,
    /// Set only when a reasoning delta streamed; a completed message snapshot
    /// can fill `reasoning` without any reasoning wall time inside the
    /// measured generation window.
    reasoning_delta_streamed: bool,
    tool_calls: Vec<RawChatToolCall>,
    policy: ChatToolCallPolicy,
    hidden_reasoning_risk: HiddenReasoningRisk,
    /// Merged usage snapshot across the stream, kept raw (before cache-bucket
    /// derivation). Chat hosts restate usage as running or final totals rather
    /// than increments, and some restate a snapshot on several chunks, so
    /// publishing each report downstream would double-count. `finish` derives
    /// and publishes one `ModelUsage` snapshot plus one throughput carrier.
    usage_snapshot: Option<RawUsage>,
    finished: bool,
}

impl Default for ChatStreamAccumulator {
    fn default() -> Self {
        Self::new(ChatToolCallPolicy::Strict, HiddenReasoningRisk::Unlikely)
    }
}

impl ChatStreamAccumulator {
    pub(crate) fn new(
        policy: ChatToolCallPolicy,
        hidden_reasoning_risk: HiddenReasoningRisk,
    ) -> Self {
        Self {
            text: String::new(),
            reasoning: ChatReasoning {
                field: ChatReasoningField::default(),
                text: String::new(),
            },
            reasoning_delta_streamed: false,
            tool_calls: Vec::new(),
            policy,
            hidden_reasoning_risk,
            usage_snapshot: None,
            finished: false,
        }
    }

    /// Consumes one SSE line. Returns whether the line counts as stream activity.
    pub(crate) fn handle_line(
        &mut self,
        line: &str,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
    ) -> Result<bool, ModelError> {
        let Some(data) = sse_data(line) else {
            return Ok(false);
        };
        if data.trim() == "[DONE]" {
            self.finished = true;
            return Ok(true);
        }
        let Some(value) = serde_json::from_str::<serde_json::Value>(data).ok() else {
            return Ok(false);
        };
        if let Some(usage) = extract_raw_usage(&value) {
            self.usage_snapshot = Some(
                self.usage_snapshot
                    .map_or(usage, |snapshot| snapshot.merge(usage)),
            );
        }
        // Ollama and LiteLLM can send [DONE] after an upstream failure.
        let choice = &value["choices"][0];
        if let Some(event) = [&value, choice]
            .into_iter()
            .find(|event| !event["error"].is_null() || event["type"] == "error")
        {
            self.emit_usage(on_event)?;
            let (error_type, message) =
                error_fields(event, ("stream_error", "error event received"));
            return Err(ModelError::ProviderReported {
                kind: provider_reported_kind(&error_type),
                error_type,
                message,
            });
        }
        if choice.is_null() {
            return Ok(true);
        }
        let finish_reason = choice.get("finish_reason").and_then(|v| v.as_str());
        if finish_reason == Some("error") {
            // Mistral and OpenRouter end a generation that failed upstream
            // this way. The partial output is not a finished turn.
            self.emit_usage(on_event)?;
            return Err(ModelError::ProviderReported {
                kind: ProviderReportedErrorKind::Unavailable,
                error_type: "finish_reason_error".into(),
                message: "provider stopped the generation with finish_reason \"error\"".into(),
            });
        }
        // Some compatible hosts omit [DONE]. Keep reading for trailing usage.
        self.finished |= finish_reason.is_some_and(|reason| !reason.trim().is_empty());
        let stop_reason = match finish_reason {
            // Mistral reports a context-limited stop as `model_length`.
            Some("length" | "model_length") => Some(ModelStopReason::MaxTokens),
            Some("content_filter") => Some(ModelStopReason::Refusal),
            _ => None,
        };
        if let Some(reason) = stop_reason {
            on_event(ModelEvent::Stopped(reason))?;
        }
        let delta = choice.get("delta");
        if let Some((field, reasoning_delta)) = delta.and_then(ChatReasoningField::find_in) {
            self.reasoning_delta_streamed = true;
            self.reasoning.field = field;
            self.reasoning.text.push_str(reasoning_delta);
            on_event(ModelEvent::ReasoningDelta(reasoning_delta.to_string()))?;
        }
        for part in delta
            .and_then(|v| v.get("content"))
            .map(content_parts)
            .unwrap_or_default()
        {
            match part {
                ContentPart::Text(text) => {
                    on_event(ModelEvent::OutputDelta(text.to_string()))?;
                    self.text.push_str(text);
                }
                ContentPart::Thinking(thinking) => {
                    self.reasoning_delta_streamed = true;
                    self.reasoning.text.push_str(&thinking);
                    on_event(ModelEvent::ReasoningDelta(thinking))?;
                }
            }
        }
        let Some(delta_tool_calls) = delta
            .and_then(|v| v.get("tool_calls"))
            .and_then(|v| v.as_array())
        else {
            if let Some(message) = choice.get("message") {
                self.merge_completed_message(message);
            }
            return Ok(true);
        };

        for delta in delta_tool_calls {
            let index = delta.get("index").and_then(|v| v.as_u64()).map_or(
                Ok(self.tool_calls.len()),
                |index| {
                    usize::try_from(index).map_err(|_| {
                        ModelError::InvalidResponse(format!(
                            "stream block index {index} out of range"
                        ))
                    })
                },
            )?;
            if index > MAX_STREAM_BLOCK_INDEX {
                return Err(ModelError::InvalidResponse(format!(
                    "stream block index {index} out of range"
                )));
            }
            while self.tool_calls.len() <= index {
                self.tool_calls.push(RawChatToolCall::default());
            }
            let call = &mut self.tool_calls[index];
            // Some hosts send the literal string "null" on continuation
            // fragments; it must not replace the id from the first fragment.
            let id = delta
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|id| !id.is_empty() && *id != "null")
                .map(str::to_string);
            if let Some(id) = &id {
                call.id = Some(id.clone());
            }
            let name = delta
                .get("function")
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            if let Some(name) = &name {
                call.name = Some(name.clone());
            }
            let arguments_fragment = tool_call_arguments_fragment(
                delta.get("function").and_then(|v| v.get("arguments")),
            );
            if !arguments_fragment.is_empty() {
                call.arguments.push_str(&arguments_fragment);
            }
            if id.is_some() || name.is_some() || !arguments_fragment.is_empty() {
                on_event(ModelEvent::ToolCallDelta {
                    index,
                    id,
                    name,
                    arguments: arguments_fragment,
                })?;
            }
        }
        // Some OpenAI-compatible hosts also put a completed message on the final
        // chunk. Prefer that snapshot when streamed tool fragments are incomplete.
        if let Some(message) = choice.get("message") {
            self.merge_completed_message(message);
        }
        Ok(true)
    }

    /// Pure finalization: builds response + reasoning without event side effects.
    pub(crate) fn into_finish(self) -> Result<ChatAssistantFinish, ModelError> {
        if !self.finished {
            return Err(ModelError::stream_ended_before("finish_reason or [DONE]"));
        }
        finalize_chat_assistant(self.text, self.reasoning, self.tool_calls, self.policy)
    }

    /// Finalizes and emits the usage snapshot, generation-output metric, and retained
    /// reasoning context through `on_event`.
    pub(crate) fn finish(
        self,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
    ) -> Result<ModelResponse, ModelError> {
        self.emit_usage(on_event)?;
        let finish = self.into_finish()?;
        emit_chat_reasoning_context(finish.reasoning, on_event)?;
        Ok(finish.response)
    }

    fn emit_usage(
        &self,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
    ) -> Result<(), ModelError> {
        let context = GenerationTokenContext {
            reasoning_streamed: self.reasoning_delta_streamed,
            hidden_reasoning_risk: self.hidden_reasoning_risk,
        };
        let generation = resolve_generation_output_tokens(
            self.usage_snapshot.and_then(RawUsage::reported_output),
            context,
        );
        if let Some(tokens) = generation {
            on_event(ModelEvent::GenerationOutputTokens(tokens))?;
        } else if self.reasoning_delta_streamed {
            on_event(ModelEvent::GenerationOutputTokens(
                rho_sdk::model::GenerationOutputTokens::Unavailable,
            ))?;
        }
        if let Some(usage) = self.usage_snapshot {
            on_event(ModelEvent::Usage(usage.into_model_usage()))?;
        }
        Ok(())
    }

    /// Fills gaps in the accumulated state from a completed message snapshot.
    fn merge_completed_message(&mut self, message: &serde_json::Value) {
        let fill_text = self.text.is_empty();
        if self.reasoning.text.is_empty() {
            if let Some((field, reasoning)) = ChatReasoningField::find_in(message) {
                self.reasoning.field = field;
                self.reasoning.text.push_str(reasoning);
            }
        }
        let fill_reasoning = self.reasoning.text.is_empty();
        for part in message
            .get("content")
            .map(content_parts)
            .unwrap_or_default()
        {
            match part {
                ContentPart::Text(text) if fill_text => self.text.push_str(text),
                ContentPart::Thinking(thinking) if fill_reasoning => {
                    self.reasoning.text.push_str(&thinking);
                }
                ContentPart::Text(_) | ContentPart::Thinking(_) => {}
            }
        }
        let Some(completed) = message.get("tool_calls").and_then(|v| v.as_array()) else {
            return;
        };
        for (fallback_index, completed_call) in completed.iter().enumerate() {
            let index = completed_call
                .get("index")
                .and_then(|v| v.as_u64())
                .and_then(|index| usize::try_from(index).ok())
                .unwrap_or(fallback_index);
            if index > MAX_STREAM_BLOCK_INDEX {
                continue;
            }
            while self.tool_calls.len() <= index {
                self.tool_calls.push(RawChatToolCall::default());
            }
            let call = &mut self.tool_calls[index];
            if call.id.as_ref().is_none_or(|id| id.is_empty()) {
                if let Some(id) = completed_call
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|id| !id.is_empty())
                {
                    call.id = Some(id.to_string());
                }
            }
            if call.name.as_ref().is_none_or(|name| name.is_empty()) {
                if let Some(name) = completed_call
                    .get("function")
                    .and_then(|v| v.get("name"))
                    .and_then(|v| v.as_str())
                    .filter(|name| !name.is_empty())
                {
                    call.name = Some(name.to_string());
                }
            }
            if call.arguments.trim().is_empty() {
                let fragment = tool_call_arguments_fragment(
                    completed_call
                        .get("function")
                        .and_then(|v| v.get("arguments")),
                );
                if !fragment.is_empty() {
                    call.arguments = fragment;
                }
            }
        }
    }
}

/// Accepts both OpenAI string fragments and hosts that emit JSON values.
fn tool_call_arguments_fragment(arguments: Option<&serde_json::Value>) -> String {
    match arguments {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(value) if !value.is_null() => value.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn line_decode_error(
    err: crate::provider_backend::line_decoder::LineDecodeError,
) -> ModelError {
    ModelError::InvalidResponse(format!("streamed response could not be decoded: {err}"))
}

pub(crate) fn sse_data(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("data:")?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

#[cfg(test)]
pub(crate) fn extract_sse_text(body: &str) -> Result<String, ModelError> {
    let mut text = String::new();
    for line in body.lines() {
        let Some(data) = sse_data(line) else {
            continue;
        };
        if data == "[DONE]" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
            continue;
        };
        match value.get("type").and_then(|v| v.as_str()) {
            Some("response.output_text.delta") => {
                if let Some(delta) = value.get("delta").and_then(|v| v.as_str()) {
                    text.push_str(delta);
                }
            }
            Some("response.completed") if text.is_empty() => {
                if let Ok(response) =
                    serde_json::from_value::<ResponsesResponse>(value["response"].clone())
                {
                    return extract_response_text(response);
                }
            }
            _ => {}
        }
    }
    if text.is_empty() {
        Err(ModelError::InvalidResponse(format!(
            "missing response text in SSE: {body}"
        )))
    } else {
        Ok(text)
    }
}

#[cfg(test)]
#[path = "stream_chat_tests.rs"]
mod stream_chat_tests;
