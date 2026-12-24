use pretty_assertions::assert_eq;

use super::*;
use crate::model::ProviderReportedErrorKind;

// Covers: terminal error events surface the provider's own code and message
// (nested `response.error` or event-level fields), and a bare `error` event
// falls back to the transport's defaults instead of the event discriminator;
// the websocket fallback classifies as retryable Unavailable; a persistent
// turn that runs out of time fails permanently, naming its deadline
// Owner: providers stream parse
#[test]
fn error_events_map_provider_fields_or_transport_fallbacks() {
    let cases = [
        (
            "response.failed nested error",
            r#"{"type":"response.failed","response":{"id":"resp_failed","status":"failed","error":{"code":"server_error","message":"upstream request failed"}}}"#,
            CodexTransport::HttpSse,
            ProviderReportedErrorKind::Unavailable,
            "server_error",
            "upstream request failed",
        ),
        (
            "event-level code and message",
            r#"{"type":"error","code":"server_error","message":"upstream unavailable"}"#,
            CodexTransport::HttpSse,
            ProviderReportedErrorKind::Unavailable,
            "server_error",
            "upstream unavailable",
        ),
        (
            "bare error over http",
            r#"{"type":"error"}"#,
            CodexTransport::HttpSse,
            ProviderReportedErrorKind::InvalidResponse,
            "response_error",
            "error event received",
        ),
        (
            "bare error over websocket",
            r#"{"type":"error"}"#,
            CodexTransport::WebSocket,
            ProviderReportedErrorKind::Unavailable,
            "websocket_error",
            "websocket error event received",
        ),
        (
            "persistent deadline exceeded",
            r#"{"type":"response.incomplete","response":{"id":"resp_late","status":"incomplete","incomplete_details":{"reason":"reasoning_deadline_exceeded"}}}"#,
            CodexTransport::HttpSse,
            ProviderReportedErrorKind::InvalidResponse,
            "reasoning_deadline_exceeded",
            "persistent reasoning reached its deadline before the model finished; send a message to continue",
        ),
    ];

    for (case, event, transport, expected_kind, expected_type, expected_message) in cases {
        let value = serde_json::from_str(event).unwrap();
        let mut state = CodexSseState::default();
        let error = handle_codex_sse_value(&value, &mut state, &mut None, transport).unwrap_err();
        let ModelError::ProviderReported {
            kind,
            error_type,
            message,
        } = error
        else {
            panic!("{case}: expected ProviderReported, got {error:?}");
        };
        assert_eq!(
            (kind, error_type.as_str(), message.as_str()),
            (expected_kind, expected_type, expected_message),
            "{case}"
        );
    }
}

// Covers: a content filter or the output limit ends the turn with its text and
// a typed stop, never running a tool call that was cut off; with nothing to
// keep (raw reasoning is no answer), or no listener for the stop, it fails
// with the provider's reason, and any other reason always does
// Owner: providers stream parse
#[test]
fn incomplete_responses_end_the_turn_or_fail_with_their_reason() {
    use rho_sdk::model::ModelStopReason::{MaxTokens, Refusal};

    const TEXT: &str = r#"{"type":"response.output_text.delta","delta":"partial"}"#;
    // Its arguments parse, so only its status tells that it was cut off.
    const CUT_OFF_CALL: &str = r#"{"type":"response.output_item.done","output_index":1,"item":{"type":"function_call","call_id":"c1","name":"bash","arguments":"{}","status":"incomplete"}}"#;
    let failed = |reason: &str| {
        Err(format!(
            "provider reported response_incomplete: incomplete response returned, reason: {reason}"
        ))
    };
    let kept = || Ok(vec![ContentBlock::Text("partial".into())]);
    let cases = [
        ("content_filter", vec![TEXT], Some(Refusal), kept()),
        ("max_output_tokens", vec![TEXT], Some(MaxTokens), kept()),
        (
            "max_output_tokens",
            vec![TEXT, CUT_OFF_CALL],
            Some(MaxTokens),
            kept(),
        ),
        (
            "max_output_tokens",
            vec![CUT_OFF_CALL],
            Some(MaxTokens),
            failed("max_output_tokens"),
        ),
        (
            "content_filter",
            vec![],
            Some(Refusal),
            failed("content_filter"),
        ),
        ("new_reason", vec![TEXT], None, failed("new_reason")),
    ];
    for (reason, events, expected_stop, expected) in cases {
        let end = serde_json::json!({"type": "response.incomplete", "response": {
            "id": "resp", "status": "incomplete", "incomplete_details": {"reason": reason},
            "output": [{"type": "reasoning", "id": "r1", "summary": [],
                "content": [{"type": "reasoning_text", "text": "thinking"}]}]}});
        let run = |listener: bool| {
            let mut state = CodexSseState::default();
            let mut stop = None;
            let mut listen = |event| {
                if let ModelEvent::Stopped(reason) = event {
                    stop = Some(reason);
                }
                Ok(())
            };
            let mut on_event: Option<
                &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
            > = if listener { Some(&mut listen) } else { None };
            let result = events
                .iter()
                .map(|event| serde_json::from_str(event).unwrap())
                .chain([end.clone()])
                .try_for_each(|event| {
                    handle_codex_sse_value(
                        &event,
                        &mut state,
                        &mut on_event,
                        CodexTransport::HttpSse,
                    )
                    .map(drop)
                })
                .and_then(|()| state.into_response())
                .map(|output| {
                    let ModelResponse::Assistant(blocks) = output.response;
                    blocks
                })
                .map_err(|error| error.to_string());
            (stop, result)
        };
        assert_eq!(
            run(/*listener*/ true),
            (expected_stop, expected),
            "{reason} {events:?}"
        );
        assert_eq!(
            run(/*listener*/ false),
            (None, failed(reason)),
            "silent {reason} {events:?}"
        );
    }
}

// Covers: a failure after streamed output still surfaces the provider error
// rather than reporting the partial content as a completed response.
// Owner: providers stream parse
#[test]
fn response_failed_after_text_delta_still_fails() {
    let mut state = CodexSseState::default();
    let mut deltas = Vec::new();
    let mut on_event: Option<&mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send)> =
        Some(&mut |event| {
            if let ModelEvent::OutputDelta(delta) = event {
                deltas.push(delta);
            }
            Ok(())
        });
    handle_codex_sse_line(
        r#"data: {"type":"response.output_text.delta","delta":"partial"}"#,
        &mut state,
        &mut on_event,
    )
    .unwrap();
    let error = handle_codex_sse_line(
        r#"data: {"type":"response.failed","response":{"error":{"type":"server_error","message":"generation failed"}}}"#,
        &mut state,
        &mut on_event,
    )
    .unwrap_err();

    assert_eq!(deltas, ["partial"]);
    assert_eq!(
        error.to_string(),
        "provider reported server_error: generation failed"
    );
}

// Covers: `response.incomplete` with reason `steered` is a completion, and
// `response.created` captures the id the steer frame needs.
// Owner: providers stream parse
#[test]
fn steered_incomplete_completes_with_created_response_id() {
    let cases = [
        (
            "created then steered incomplete",
            [
                r#"data: {"type":"response.created","response":{"id":"resp_1","status":"in_progress"}}"#,
                r#"data: {"type":"response.output_text.delta","delta":"partial"}"#,
                r#"data: {"type":"response.incomplete","response":{"id":"resp_ignored","status":"incomplete","incomplete_details":{"reason":"steered"},"output_text":"partial"}}"#,
            ]
            .as_slice(),
            Some("resp_1"),
            true,
        ),
        (
            "completed still captures id from the completed envelope",
            [
                r#"data: {"type":"response.created","response":{"id":"resp_created"}}"#,
                r#"data: {"type":"response.output_text.delta","delta":"done"}"#,
                r#"data: {"type":"response.completed","response":{"id":"resp_completed","output_text":"done"}}"#,
            ]
            .as_slice(),
            Some("resp_completed"),
            false,
        ),
    ];

    for (name, lines, expected_id, expected_steered) in cases {
        let mut state = CodexSseState::default();
        for line in lines {
            handle_codex_sse_line(line, &mut state, &mut None).unwrap();
        }
        let response = state.into_response().unwrap();
        assert_eq!(response.response_id.as_deref(), expected_id, "{name}");
        assert_eq!(response.steered, expected_steered, "{name}");
    }
}

// Covers: only a `response.completed` empty turn is a retryable
// `empty_assistant`. An empty steered incomplete must stay permanent, because a
// retry would replay the pre-steer request and drop the steer.
// Owner: providers stream parse
#[test]
fn empty_turn_retries_only_when_completed_without_steer() {
    let cases = [
        (
            "completed",
            r#"data: {"type":"response.completed","response":{"id":"resp_1","status":"completed"}}"#,
            Some("empty_assistant"),
        ),
        (
            "steered incomplete",
            r#"data: {"type":"response.incomplete","response":{"id":"resp_1","status":"incomplete","incomplete_details":{"reason":"steered"}}}"#,
            None,
        ),
        (
            "no terminal event",
            r#"data: {"type":"response.created","response":{"id":"resp_1","status":"in_progress"}}"#,
            None,
        ),
    ];

    for (name, line, expected_retryable_type) in cases {
        let mut state = CodexSseState::default();
        handle_codex_sse_line(line, &mut state, &mut None).unwrap();
        let retryable_type = match state.into_response().unwrap_err() {
            ModelError::RetryableInvalidResponse { error_type, .. } => Some(error_type),
            ModelError::InvalidResponse(_) => None,
            other => panic!("{name}: unexpected error {other:?}"),
        };
        assert_eq!(retryable_type.as_deref(), expected_retryable_type, "{name}");
    }
}

// Covers: capped responses retain billed usage and throughput, including hosts
// that report event-level usage rather than nesting it under response.
// Owner: providers stream parse
#[test]
fn response_incomplete_reports_usage() {
    for nested_usage in [true, false] {
        for reasoning_tokens in [Some(0), None] {
            let mut value = serde_json::json!({
                "type": "response.incomplete",
                "response": {"id": "resp_capped", "status": "incomplete",
                    "incomplete_details": {"reason": "max_output_tokens"}}
            });
            let mut usage = serde_json::json!({"input_tokens": 22400, "output_tokens": 1,
                "total_tokens": 22401, "input_tokens_details": {"cached_tokens": 22357}});
            if let Some(tokens) = reasoning_tokens {
                usage["output_tokens_details"] = serde_json::json!({ "reasoning_tokens": tokens });
            }
            if nested_usage {
                value["response"]["usage"] = usage;
            } else {
                value["usage"] = usage;
            }
            let mut state = CodexSseState::default();
            let mut events = Vec::new();
            handle_codex_sse_value(
                &value,
                &mut state,
                &mut Some(&mut |event| {
                    events.push(event);
                    Ok(())
                }),
                CodexTransport::HttpSse,
            )
            .unwrap();
            let generation = if reasoning_tokens.is_some() {
                rho_sdk::model::GenerationOutputTokens::Reported(1)
            } else {
                rho_sdk::model::GenerationOutputTokens::Unavailable
            };
            assert_eq!(
                events,
                vec![
                    ModelEvent::Stopped(rho_sdk::model::ModelStopReason::MaxTokens),
                    ModelEvent::GenerationOutputTokens(generation),
                    ModelEvent::Usage(crate::model::ModelUsage {
                        input_tokens: Some(43),
                        output_tokens: Some(1),
                        cache_read_tokens: Some(22_357),
                        total_tokens: Some(22_401),
                        ..crate::model::ModelUsage::default()
                    }),
                ]
            );
        }
    }
}
