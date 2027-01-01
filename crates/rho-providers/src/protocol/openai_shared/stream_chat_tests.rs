use crate::model::{ContentBlock, ModelEvent, ModelResponse, ToolCall};
use crate::protocol::openai_chat::{ChatStreamAccumulator, ChatToolCallPolicy};
use crate::protocol::openai_shared::usage::HiddenReasoningRisk;
use pretty_assertions::assert_eq;
use serde_json::json;

// Covers: reasoning_content deltas must accumulate and emit provider context
// Owner: openai chat completions streaming
#[test]
fn chat_stream_emits_reasoning_content_provider_context() {
    let mut chat_stream = ChatStreamAccumulator::default();
    let mut events = Vec::new();
    let mut on_event = |event: ModelEvent| {
        events.push(event);
        Ok(())
    };

    chat_stream
        .handle_line(
            r#"data: {"choices":[{"delta":{"reasoning_content":"plan "}}]}"#,
            &mut on_event,
        )
        .unwrap();
    chat_stream
        .handle_line(
            r#"data: {"choices":[{"delta":{"reasoning_content":"next"}}]}"#,
            &mut on_event,
        )
        .unwrap();
    chat_stream
        .handle_line(
            r#"data: {"choices":[{"finish_reason":"tool_calls","delta":{"tool_calls":[{"index":0,"id":"call-1","type":"function","function":{"name":"bash","arguments":"{\"command\":\"pwd\"}"}}]}}]}"#,
            &mut on_event,
        )
        .unwrap();

    let response = chat_stream.finish(&mut on_event).unwrap();

    assert!(matches!(
        response,
        ModelResponse::Assistant(blocks)
            if matches!(
                blocks.as_slice(),
                [ContentBlock::ToolCall(call)] if call.id == "call-1" && call.name == "bash"
            )
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::ReasoningDelta(text) if text == "plan "
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::ProviderContext {
            kind,
            position: Some(0),
            data, .. } if kind == "openai_chat_reasoning_content"
            && data.as_str() == Some("plan next")
    )));
}

// Covers: streamed tool-call argument fragments must assemble into one call
// Owner: openai chat completions streaming
#[test]
fn accumulates_streamed_tool_call_deltas() {
    let mut chat_stream = ChatStreamAccumulator::default();
    chat_stream
        .handle_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","type":"function","function":{"name":"bash","arguments":"{\"command\":"}}]}}]}"#,
            &mut |_| Ok(()),
        )
        .unwrap();
    chat_stream
        .handle_line(
            // Some hosts repeat a literal "null" id on continuation fragments.
            r#"data: {"choices":[{"finish_reason":"tool_calls","delta":{"tool_calls":[{"index":0,"id":"null","function":{"arguments":"\"pwd\"}"}}]}}]}"#,
            &mut |_| Ok(()),
        )
        .unwrap();

    let response = chat_stream.finish(&mut |_| Ok(())).unwrap();
    assert_eq!(
        response,
        ModelResponse::Assistant(vec![ContentBlock::ToolCall(ToolCall::new(
            "call-1".into(),
            "bash".into(),
            json!({"command": "pwd"})
        ))])
    );
}

// Covers: reasoning that only appears in the final message snapshot never
// streamed, so itemized reasoning tokens must still subtract from the
// throughput numerator instead of reporting the inflated aggregate total
// Owner: openai chat completions streaming
#[test]
fn final_snapshot_reasoning_does_not_count_as_streamed_for_throughput() {
    let mut chat_stream =
        ChatStreamAccumulator::new(ChatToolCallPolicy::Strict, HiddenReasoningRisk::Possible);
    let mut events = Vec::new();
    let mut on_event = |event: ModelEvent| {
        events.push(event);
        Ok(())
    };

    chat_stream
        .handle_line(
            r#"data: {"choices":[{"delta":{"content":"answer"}}]}"#,
            &mut on_event,
        )
        .unwrap();
    chat_stream
        .handle_line(
            r#"data: {"usage":{"prompt_tokens":10,"completion_tokens":30,"completion_tokens_details":{"reasoning_tokens":12}},"choices":[{"delta":{},"finish_reason":"stop","message":{"role":"assistant","content":"answer","reasoning_content":"hidden chain"}}]}"#,
            &mut on_event,
        )
        .unwrap();

    let response = chat_stream.finish(&mut on_event).unwrap();

    assert!(matches!(
        response,
        ModelResponse::Assistant(blocks)
            if matches!(blocks.as_slice(), [ContentBlock::Text(text)] if text == "answer")
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::GenerationOutputTokens(rho_sdk::model::GenerationOutputTokens::Reported(18),)
    )));
}

// Covers: a final usage snapshot without cache details must not combine its
// raw input total with cache buckets retained from an earlier snapshot
// Owner: openai chat completions streaming
#[test]
fn partial_final_usage_snapshot_keeps_input_buckets_disjoint() {
    let mut chat_stream = ChatStreamAccumulator::default();
    let mut events = Vec::new();
    let mut on_event = |event: ModelEvent| {
        events.push(event);
        Ok(())
    };

    chat_stream
        .handle_line(
            r#"data: {"usage":{"prompt_tokens":100,"prompt_tokens_details":{"cached_tokens":50},"completion_tokens":1},"choices":[{"finish_reason":"stop","delta":{"content":"a"}}]}"#,
            &mut on_event,
        )
        .unwrap();
    chat_stream
        .handle_line(
            r#"data: {"usage":{"prompt_tokens":100,"completion_tokens":2},"choices":[]}"#,
            &mut on_event,
        )
        .unwrap();

    chat_stream.finish(&mut on_event).unwrap();

    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::Usage(usage)
            if usage.input_tokens == Some(50)
                && usage.cache_read_tokens == Some(50)
                && usage.output_tokens == Some(2)
    )));
}
// Owner: openai chat completions streaming
#[test]
fn streamed_tool_calls_tolerate_qwen_style_quirks() {
    let mut chat_stream =
        ChatStreamAccumulator::new(ChatToolCallPolicy::Lenient, HiddenReasoningRisk::Unlikely);
    // index 1 first leaves a hole at 0; arguments arrive as a JSON object value.
    chat_stream
        .handle_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"id":"dup","type":"function","function":{"name":"bash","arguments":{"command":"pwd"}}}]}}]}"#,
            &mut |_| Ok(()),
        )
        .unwrap();
    chat_stream
        .handle_line(
            r#"data: {"choices":[{"finish_reason":"tool_calls","delta":{"tool_calls":[{"index":2,"id":"dup","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"a.rs\"}"}}]}}]}"#,
            &mut |_| Ok(()),
        )
        .unwrap();

    let response = chat_stream.finish(&mut |_| Ok(())).unwrap();
    assert_eq!(
        response,
        ModelResponse::Assistant(vec![
            ContentBlock::ToolCall(ToolCall::new(
                "dup".into(),
                "bash".into(),
                json!({"command": "pwd"})
            )),
            ContentBlock::ToolCall(ToolCall::new(
                "dup_2".into(),
                "read_file".into(),
                json!({"path": "a.rs"})
            )),
        ])
    );
}

// Covers: non-object argument JSON must fail loud, not become invented parameters
// Owner: openai chat completions tool-call normalization
#[test]
fn chat_tool_calls_reject_non_object_arguments() {
    let mut chat_stream = ChatStreamAccumulator::default();
    chat_stream
        .handle_line(
            r#"data: {"choices":[{"finish_reason":"tool_calls","delta":{"tool_calls":[{"index":0,"id":"call-1","type":"function","function":{"name":"bash","arguments":"42"}}]}}]}"#,
            &mut |_| Ok(()),
        )
        .unwrap();

    let err = chat_stream.finish(&mut |_| Ok(())).unwrap_err();
    assert!(matches!(
        err,
        crate::model::ModelError::InvalidResponse(message)
            if message == "tool call arguments for bash are not a JSON object"
    ));
}

// Covers: final message snapshot can complete tool calls missing from deltas
// Owner: openai chat completions streaming
#[test]
fn final_message_snapshot_fills_incomplete_streamed_tool_calls() {
    let mut chat_stream = ChatStreamAccumulator::default();
    chat_stream
        .handle_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-9","function":{"name":"bash"}}]}}]}"#,
            &mut |_| Ok(()),
        )
        .unwrap();
    chat_stream
        .handle_line(
            r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls","message":{"role":"assistant","content":"","tool_calls":[{"id":"call-9","type":"function","function":{"name":"bash","arguments":"{\"command\":\"ls\"}"}}]}}]}"#,
            &mut |_| Ok(()),
        )
        .unwrap();

    let response = chat_stream.finish(&mut |_| Ok(())).unwrap();
    let ModelResponse::Assistant(blocks) = response;
    assert!(matches!(
        blocks.as_slice(),
        [ContentBlock::ToolCall(call)]
            if call.id == "call-9"
                && call.name == "bash"
                && call.arguments == json!({"command":"ls"})
                && call.arguments.is_object()
                && !call.id.is_empty()
    ));
}

// Covers: chat finish_reason length/content_filter reach the SDK as a typed stop
// Owner: openai chat completions streaming
#[test]
fn chat_finish_reason_reports_early_stops() {
    use rho_sdk::model::ModelStopReason;

    for (finish_reason, expected) in [
        ("stop", None),
        ("tool_calls", None),
        ("length", Some(ModelStopReason::MaxTokens)),
        ("model_length", Some(ModelStopReason::MaxTokens)),
        ("content_filter", Some(ModelStopReason::Refusal)),
    ] {
        let mut chat_stream = ChatStreamAccumulator::default();
        let mut stops = Vec::new();
        let mut on_event = |event: ModelEvent| {
            if let ModelEvent::Stopped(reason) = event {
                stops.push(reason);
            }
            Ok(())
        };
        chat_stream
            .handle_line(
                r#"data: {"choices":[{"delta":{"content":"partial"}}]}"#,
                &mut on_event,
            )
            .unwrap();
        chat_stream
            .handle_line(
                &format!(
                    r#"data: {{"choices":[{{"delta":{{}},"finish_reason":"{finish_reason}"}}]}}"#
                ),
                &mut on_event,
            )
            .unwrap();

        let response = chat_stream.finish(&mut on_event).unwrap();

        assert_eq!(
            response,
            ModelResponse::Assistant(vec![ContentBlock::Text("partial".into())])
        );
        assert_eq!(stops, Vec::from_iter(expected), "{finish_reason}");
    }
}

// Covers: Mistral streams thinking as content chunk lists, and one list can
// close the thinking and open the answer; neither part may be dropped, and the
// thinking must be retained for same-model replay
// Owner: openai chat completions streaming
#[test]
fn chat_stream_reads_thinking_and_text_content_chunks() {
    let mut chat_stream = ChatStreamAccumulator::default();
    let mut events = Vec::new();
    let mut on_event = |event: ModelEvent| {
        events.push(event);
        Ok(())
    };
    for line in [
        r#"data: {"choices":[{"delta":{"role":"assistant","content":[{"type":"thinking","thinking":[{"type":"text","text":"plan "}]}]}}]}"#,
        r#"data: {"choices":[{"delta":{"content":[{"type":"thinking","thinking":[{"type":"text","text":"done"}]},{"type":"text","text":"The "}]}}]}"#,
        r#"data: {"choices":[{"delta":{"content":"answer"},"finish_reason":"stop"}]}"#,
    ] {
        chat_stream.handle_line(line, &mut on_event).unwrap();
    }

    let response = chat_stream.finish(&mut on_event).unwrap();

    assert_eq!(
        response,
        ModelResponse::Assistant(vec![ContentBlock::Text("The answer".into())])
    );
    let reasoning = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ReasoningDelta(text) => Some(text.as_str()),
            ModelEvent::ProviderContext { kind, data, .. }
                if kind == "openai_chat_reasoning_content" =>
            {
                data.as_str()
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(reasoning, ["plan ", "done", "plan done"]);
}

// Covers: a generation the host aborted with finish_reason "error" must fail
// as a retryable provider error instead of committing partial output
// Owner: openai chat completions streaming
#[test]
fn chat_finish_reason_error_fails_retryably() {
    use crate::model::{ModelError, ProviderReportedErrorKind};

    let mut chat_stream = ChatStreamAccumulator::default();
    chat_stream
        .handle_line(
            r#"data: {"choices":[{"delta":{"content":"partial"}}]}"#,
            &mut |_| Ok(()),
        )
        .unwrap();

    let error = chat_stream
        .handle_line(
            r#"data: {"choices":[{"delta":{},"finish_reason":"error"}]}"#,
            &mut |_| Ok(()),
        )
        .unwrap_err();

    assert!(
        matches!(
            error,
            ModelError::ProviderReported {
                kind: ProviderReportedErrorKind::Unavailable,
                ..
            }
        ),
        "{error:?}"
    );
}

// Covers: complete JSON arguments alone must not authorize a tool from a broken stream.
// Owner: Chat Completions stream assembly.
#[test]
fn chat_interrupted_tool_call_is_not_executable() {
    use rho_sdk::ProviderErrorKind::{ContextOverflow, InvalidResponse, RateLimit, Unavailable};
    for (tail, kind, retryable) in [
        (None, InvalidResponse, true),
        (
            Some(json!({"error":{"message":"upstream disconnected"}})),
            Unavailable,
            true,
        ),
        (
            Some(json!({"error":{"type":"server_error"}})),
            Unavailable,
            true,
        ),
        (
            Some(json!({"error":{"code":503,"type":"internal_server_error"}})),
            Unavailable,
            true,
        ),
        (Some(json!({"type":"error","code":429})), RateLimit, true),
        (
            Some(json!({"error":{"type":"insufficient_quota","code":429}})),
            RateLimit,
            false,
        ),
        (
            Some(json!({"error":{"code":400,"type":"exceed_context_size_error"}})),
            ContextOverflow,
            false,
        ),
        (
            Some(json!({"error":{"code":"model_not_found"}})),
            InvalidResponse,
            false,
        ),
    ] {
        let mut stream = ChatStreamAccumulator::default();
        let call = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"write","arguments":"{}"}}]}}]}"#;
        stream.handle_line(call, &mut |_| Ok(())).unwrap();
        let result = tail
            .as_ref()
            .map_or(Ok(()), |frame| {
                stream.handle_line(&format!("data: {frame}"), &mut |_| Ok(()))?;
                stream.handle_line("data: [DONE]", &mut |_| Ok(()))?;
                Ok(())
            })
            .and_then(|()| stream.finish(&mut |_| Ok(())));
        let error =
            crate::providers::sdk_contract::provider_error_from_model_error(result.unwrap_err());
        assert_eq!(
            (error.kind(), error.is_retryable()),
            (kind, retryable),
            "{tail:?}"
        );
    }
}
