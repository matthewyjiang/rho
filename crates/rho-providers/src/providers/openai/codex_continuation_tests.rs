use super::*;
use crate::model::{ContentBlock, ModelResponse};
use crate::protocol::openai_responses::codex_input_items;
use serde_json::json;

fn body(input: Vec<Value>) -> Value {
    json!({
        "model": "gpt-5-codex",
        "instructions": "system",
        "input": input,
        "store": false,
        "stream": true,
        "tools": [{"type":"function","name":"read","parameters":{"type":"object"}}],
        "tool_choice": "auto",
        "reasoning": {"effort":"low","summary":"auto"},
    })
}

fn candidate(input: Vec<Value>) -> CodexContinuationCandidate {
    CodexContinuationCandidate::from_responses_body(&body(input).into())
}

fn input_json(messages: &[Message]) -> Vec<Value> {
    codex_input_items(messages, &mut Vec::new())
        .unwrap()
        .iter()
        .map(InputItem::json)
        .collect()
}

fn text_response(text: &str) -> ModelResponse {
    ModelResponse::Assistant(vec![ContentBlock::Text(text.into())])
}

#[test]
fn continuation_uses_only_new_user_input_after_server_assistant_output() {
    let first = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"one"}]}),
    ]);
    let next = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"one"}]}),
        json!({"role":"assistant","content":"two"}),
        json!({"role":"user","content":[{"type":"input_text","text":"three"}]}),
    ]);
    let mut state = CodexContinuationState::default();
    state.record_success(
        first,
        CodexContinuationResponse::from_response(
            &text_response("two"),
            Some("resp_1".into()),
            vec![json!({"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"two"}]})],
        ),
    );

    let plan = state
        .continuation_delta(&next)
        .expect("snapshot extends this turn")
        .json();

    assert_eq!(plan["previous_response_id"], "resp_1");
    assert_eq!(
        plan["input"],
        json!([{"role":"user","content":[{"type":"input_text","text":"three"}]}])
    );
}

#[test]
fn continuation_retains_tool_result_after_server_function_call() {
    let first = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"read it"}]}),
    ]);
    let next = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"read it"}]}),
        json!({"type":"function_call","call_id":"call_1","name":"read","arguments":"{}"}),
        json!({"type":"function_call_output","call_id":"call_1","output":"contents"}),
    ]);
    let response = ModelResponse::Assistant(vec![ContentBlock::ToolCall(
        crate::model::ToolCall::new("call_1".into(), "read".into(), json!({})),
    )]);
    let mut state = CodexContinuationState::default();
    state.record_success(
        first,
        CodexContinuationResponse::from_response(
            &response,
            Some("resp_1".into()),
            vec![json!({"id":"fc_1","type":"function_call","call_id":"call_1","name":"read","arguments":"{}"})],
        ),
    );

    let plan = state
        .continuation_delta(&next)
        .expect("snapshot extends this turn")
        .json();

    assert_eq!(plan["previous_response_id"], "resp_1");
    assert_eq!(
        plan["input"],
        json!([{"type":"function_call_output","call_id":"call_1","output":"contents"}])
    );
}

#[test]
fn continuation_accepts_semantically_equivalent_function_call_arguments() {
    let first = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"read it"}]}),
    ]);
    let next = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"read it"}]}),
        json!({"type":"function_call","call_id":"call_1","name":"read","arguments":"{\"line_end\":10,\"path\":\"README.md\"}"}),
        json!({"type":"function_call_output","call_id":"call_1","output":"contents"}),
    ]);
    let response =
        ModelResponse::Assistant(vec![ContentBlock::ToolCall(crate::model::ToolCall::new(
            "call_1".into(),
            "read".into(),
            json!({"line_end": 10, "path": "README.md"}),
        ))]);
    let mut state = CodexContinuationState::default();
    state.record_success(
        first,
        CodexContinuationResponse::from_response(
            &response,
            Some("resp_1".into()),
            vec![json!({
                "id":"fc_1",
                "type":"function_call",
                "call_id":"call_1",
                "name":"read",
                "arguments":"{ \"path\" : \"README.md\", \"line_end\" : 10 }",
            })],
        ),
    );

    let plan = state
        .continuation_delta(&next)
        .expect("snapshot extends this turn")
        .json();

    assert_eq!(plan["previous_response_id"], "resp_1");
    assert_eq!(
        plan["input"],
        json!([{"type":"function_call_output","call_id":"call_1","output":"contents"}])
    );
}

#[test]
fn continuation_falls_back_to_full_request_when_server_output_is_unavailable() {
    let first = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"one"}]}),
    ]);
    let next = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"one"}]}),
        json!({"role":"assistant","content":"two"}),
        json!({"role":"user","content":[{"type":"input_text","text":"three"}]}),
    ]);
    let mut state = CodexContinuationState::default();
    state.record_success(
        first,
        CodexContinuationResponse::from_response(
            &text_response("two"),
            Some("resp_1".into()),
            Vec::new(),
        ),
    );

    assert_eq!(state.continuation_delta(&next), None);
}

#[test]
fn continuation_falls_back_to_full_request_when_request_properties_change() {
    let first = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"one"}]}),
    ]);
    let next_body = json!({
        "model": "gpt-5-codex",
        "instructions": "changed system",
        "input": [
            {"role":"user","content":[{"type":"input_text","text":"one"}]},
            {"role":"assistant","content":"two"},
            {"role":"user","content":[{"type":"input_text","text":"three"}]},
        ],
        "store": false,
        "stream": true,
        "tools": [{"type":"function","name":"read","parameters":{"type":"object"}}],
        "tool_choice": "auto",
        "reasoning": {"effort":"low","summary":"auto"},
    });
    let next = CodexContinuationCandidate::from_responses_body(&next_body.into());
    let mut state = CodexContinuationState::default();
    state.record_success(
        first,
        CodexContinuationResponse::from_response(
            &text_response("two"),
            Some("resp_1".into()),
            vec![json!({"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"two"}]})],
        ),
    );

    assert_eq!(state.continuation_delta(&next), None);
}

#[test]
fn continuation_falls_back_to_full_request_for_unrepresentable_server_output() {
    let first = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"one"}]}),
    ]);
    let next = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"one"}]}),
        json!({"role":"assistant","content":"two"}),
        json!({"role":"user","content":[{"type":"input_text","text":"three"}]}),
    ]);
    let mut state = CodexContinuationState::default();
    state.record_success(
        first,
        CodexContinuationResponse::from_response(
            &text_response("two"),
            Some("resp_1".into()),
            vec![json!({"type":"web_search_call","id":"search_1"})],
        ),
    );

    assert_eq!(state.continuation_delta(&next), None);
}

// Covers: GPT-6 effort changes must stay on configuration_update so WS deltas keep working
// Owner: openai Codex continuation
#[test]
fn gpt6_reasoning_change_keeps_request_properties_and_deltas_update_item() {
    use crate::model::{AssistantMessage, Message, ModelRequest, ProviderContextBlock};
    use crate::reasoning::ReasoningLevel;
    use pretty_assertions::assert_eq;

    use super::super::codex_request::{
        build_responses_create_body, codex_test_auth, ResponsesProfile,
    };
    use super::super::configuration_update::REASONING_EFFORT_NOTE;
    use super::super::reasoning::OpenAiReasoningProfile;

    let profile = ResponsesProfile::from_auth(&codex_test_auth(), "gpt-6-astra");
    let identity = profile.identity().clone();
    let first_messages = [Message::user_text("one")];
    let first = build_responses_create_body(
        &profile,
        &OpenAiReasoningProfile::unknown(),
        ModelRequest {
            messages: &first_messages,
            tools: &[],
            cancellation: Default::default(),
            reasoning_level: ReasoningLevel::Low,
            prompt_cache_key: None,
        },
        &rho_sdk::provider::ModelRequestOptions::default(),
        /*hosted_web_search*/ true,
        &std::collections::BTreeSet::new(),
    )
    .unwrap()
    .body;
    let next_messages = [
        Message::user_text("one"),
        Message::assistant(AssistantMessage {
            content: vec![ContentBlock::Text("two".into())],
            provenance: Some(identity.clone()),
            reasoning_summary: None,
            provider_context: vec![ProviderContextBlock {
                identity,
                kind: REASONING_EFFORT_NOTE.into(),
                position: None,
                data: json!("low"),
                replay: crate::model::ReplayScope::Never,
            }],
        }),
        Message::user_text("three"),
    ];
    let next = build_responses_create_body(
        &profile,
        &OpenAiReasoningProfile::unknown(),
        ModelRequest {
            messages: &next_messages,
            tools: &[],
            cancellation: Default::default(),
            reasoning_level: ReasoningLevel::High,
            prompt_cache_key: None,
        },
        &rho_sdk::provider::ModelRequestOptions::default(),
        /*hosted_web_search*/ true,
        &std::collections::BTreeSet::new(),
    )
    .unwrap()
    .body;

    assert_eq!(
        first.members_without(&["input"]),
        next.members_without(&["input"])
    );
    assert_eq!(first.get("reasoning").unwrap()["effort"], "low");

    let first_candidate = CodexContinuationCandidate::from_responses_body(&first);
    let next_candidate = CodexContinuationCandidate::from_responses_body(&next);
    let mut state = CodexContinuationState::default();
    state.record_success(
        first_candidate,
        CodexContinuationResponse::from_response(
            &text_response("two"),
            Some("resp_1".into()),
            vec![json!({"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"two"}]})],
        ),
    );

    let plan = state
        .continuation_delta(&next_candidate)
        .expect("snapshot extends this turn")
        .json();
    assert_eq!(plan["previous_response_id"], "resp_1");
    assert_eq!(
        plan["input"],
        json!([
            {"type":"configuration_update","reasoning":{"effort":"high"}},
            {"role":"user","content":[{"type":"input_text","text":"three"}]},
        ])
    );
}

// Covers: extra `"async": true` on a server function_call still matches the
// local representation, and the next delta is only the tool result.
// Owner: openai Codex continuation
#[test]
fn continuation_matches_function_call_when_server_item_is_async() {
    let first = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"delegate"}]}),
    ]);
    let next = candidate(vec![
        json!({"role":"user","content":[{"type":"input_text","text":"delegate"}]}),
        json!({"type":"function_call","call_id":"call_1","name":"one_agent","arguments":"{}","async":true}),
        json!({"type":"function_call_output","call_id":"call_1","output":"done"}),
    ]);
    let response = ModelResponse::Assistant(vec![ContentBlock::ToolCall(
        crate::model::ToolCall::new("call_1".into(), "one_agent".into(), json!({})),
    )]);
    let mut state = CodexContinuationState::default();
    state.record_success(
        first,
        CodexContinuationResponse::from_response(
            &response,
            Some("resp_1".into()),
            vec![json!({
                "id":"fc_1",
                "type":"function_call",
                "call_id":"call_1",
                "name":"one_agent",
                "arguments":"{}",
                "async":true
            })],
        ),
    );

    let plan = state
        .continuation_delta(&next)
        .expect("snapshot extends this turn")
        .json();

    assert_eq!(plan["previous_response_id"], "resp_1");
    assert_eq!(
        plan["input"],
        json!([{"type":"function_call_output","call_id":"call_1","output":"done"}])
    );
}

// Covers: ephemeral suffix handling must not relax matching of durable history
// or locally replayed server output, including context-like data in the middle.
// Owner: openai Codex continuation
#[test]
fn continuation_with_context_fails_closed_on_history_rewrites() {
    use pretty_assertions::assert_eq;

    let context = input_json(&[Message::model_context("live")]);
    let historical_context = input_json(&[Message::model_context("historical")]);
    let original = json!({"role":"user","content":[{"type":"input_text","text":"one"}]});
    let assistant = json!({"role":"assistant","content":"two"});
    let next_user = json!({"role":"user","content":[{"type":"input_text","text":"three"}]});
    let first = candidate(vec![
        original.clone(),
        historical_context[0].clone(),
        original.clone(),
        context[0].clone(),
    ]);
    let baseline = vec![
        original,
        historical_context[0].clone(),
        json!({"role":"user","content":[{"type":"input_text","text":"one"}]}),
        assistant,
        next_user,
        context[0].clone(),
    ];
    let response = CodexContinuationResponse::from_response(
        &text_response("two"),
        Some("resp_1".into()),
        vec![
            json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"two"}]}),
        ],
    );
    let mut state = CodexContinuationState::default();
    state.record_success(first.clone(), response.clone());
    let delta = state
        .continuation_delta(&candidate(baseline.clone()))
        .expect("unchanged durable history extends")
        .json();
    assert_eq!(delta["input"], json!(baseline[4..]));
    for (name, index, replacement) in [
        (
            "rewritten user",
            0,
            json!({"role":"user","content":"rewritten"}),
        ),
        ("rewritten historical context", 1, context[0].clone()),
        (
            "rewritten server output",
            3,
            json!({"role":"assistant","content":"rewritten"}),
        ),
    ] {
        let mut rewritten = baseline.clone();
        rewritten[index] = replacement;
        let mut state = CodexContinuationState::default();
        state.record_success(first.clone(), response.clone());
        assert_eq!(
            state.continuation_delta(&candidate(rewritten)),
            None,
            "{name}"
        );
        // A mismatch must clear the snapshot, not allow a later request to
        // accidentally revive the earlier server context.
        assert_eq!(
            state.continuation_delta(&candidate(baseline.clone())),
            None,
            "{name}"
        );
    }
}

// Covers: a loosely compared tool result would chain onto a server context
// that holds the old one; a strictly compared one would resend all history.
// Owner: openai Codex continuation
#[test]
fn continuation_compares_the_content_of_tool_results() {
    use crate::model::{ImageContent, ToolResult};
    use pretty_assertions::assert_eq;

    let candidate = |output: &str, image: &str, rest: &[Message]| {
        let result = ToolResult::succeeded("call_1", output).with_images(vec![ImageContent {
            mime_type: "image/png".into(),
            data: image.into(),
        }]);
        let mut messages = vec![
            Message::user_text("one"),
            Message::ToolResult(result.into()),
        ];
        messages.extend_from_slice(rest);
        CodexContinuationCandidate {
            request_properties: Map::new(),
            input: codex_input_items(&messages, &mut Vec::new()).unwrap(),
        }
    };
    let next = [
        Message::Assistant(vec![ContentBlock::Text("two".into())].into()),
        Message::user_text("three"),
    ];
    for (name, output, image, chains) in [
        ("equal copy", "contents", "aW1hZ2U=", true),
        ("rewritten output", "rewritten", "aW1hZ2U=", false),
        ("rewritten image", "contents", "cmV3cml0ZQ==", false),
    ] {
        let mut state = CodexContinuationState::default();
        state.record_success(
            candidate("contents", "aW1hZ2U=", &[]),
            CodexContinuationResponse::from_response(
                &text_response("two"),
                Some("resp_1".into()),
                vec![json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"two"}]})],
            ),
        );
        let delta = state
            .continuation_delta(&candidate(output, image, &next))
            .map(|body| body.json()["input"].take());
        let expected = chains.then(|| json!(input_json(&next[1..])));
        assert_eq!(delta, expected, "{name}");
    }
}

// Covers: user stamps are the only times in the request, so the next request
// still replays the server's output byte for byte and chains on
// `previous_response_id`; only the new stamped user message is sent.
// Owner: Codex continuation matching.
#[test]
fn continuation_chains_across_stamped_user_messages() {
    use rho_sdk::model::{AssistantMessage, MessageTime};

    let sent = MessageTime::from_parts(1_794_461_940, -5 * 3600).unwrap();
    let user = |text: &str| Message::user_text(format!("{sent}\n{text}"));
    let first = user("one");
    let answer = Message::assistant(AssistantMessage::from_content(vec![ContentBlock::Text(
        "two".into(),
    )]));
    let next = user("three");
    let mut state = CodexContinuationState::default();
    state.record_success(
        candidate(input_json(std::slice::from_ref(&first))),
        CodexContinuationResponse::from_response(
            &text_response("two"),
            Some("resp_1".into()),
            vec![json!({"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"two"}]})],
        ),
    );

    let plan = state
        .continuation_delta(&candidate(input_json(&[first, answer, next.clone()])))
        .expect("the reply replays as the server holds it")
        .json();

    assert_eq!(
        (&plan["previous_response_id"], &plan["input"]),
        (&json!("resp_1"), &Value::Array(input_json(&[next])))
    );
}
