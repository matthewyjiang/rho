use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::*;

/// The assistant message a chat request sends for `message`.
fn built_message(
    message: &Message,
    target: Option<&ModelIdentity>,
    replay: ChatReasoningReplay,
) -> Result<OpenAiMessage, ModelError> {
    match to_openai_message_for_target(message.into(), target, replay)? {
        Some(ChatMessage::Built(message)) => Ok(message),
        _ => panic!("an assistant message is built up front"),
    }
}

/// The input items a Responses request to `target` sends for `message`.
fn responses_items(message: &Message, target: &ModelIdentity) -> Vec<Value> {
    codex_input_items_for_target(std::slice::from_ref(message), &mut Vec::new(), Some(target))
        .unwrap()
        .iter()
        .map(InputItem::json)
        .collect()
}

#[test]
fn chat_handoff_keeps_foreign_reasoning_summary_as_tagged_text() {
    let source = crate::model::ModelIdentity::new("openai-codex", "openai-responses", "gpt-test");
    let target =
        crate::model::ModelIdentity::new("openai", "openai-chat-completions", "gpt-chat-test");
    let message = Message::assistant(crate::model::AssistantMessage {
        content: vec![ContentBlock::Text("answer".into())],
        provenance: Some(source),
        reasoning_summary: Some("verified it".into()),
        provider_context: Vec::new(),
    });

    let converted = built_message(
        &message,
        Some(&target),
        ChatReasoningReplay::ReasoningContent,
    )
    .unwrap();
    let content = converted.content.unwrap().as_str().unwrap().to_string();

    assert!(content.contains("answer"));
    assert!(content.contains("<reasoning_summary>"));
    assert!(content.contains("verified it"));
}

// Covers: Qwen-style reasoning_content must replay on same-model tool loops
// Owner: openai chat completions history conversion
#[test]
fn chat_handoff_replays_reasoning_content_for_exact_model() {
    let identity = crate::model::ModelIdentity::new(
        "qwen-token-plan",
        "openai-chat-completions",
        "qwen3.8-max",
    );
    let message = Message::assistant(crate::model::AssistantMessage {
        content: vec![ContentBlock::ToolCall(ToolCall::new(
            "call_1".into(),
            "bash".into(),
            json!({"command": "pwd"}),
        ))],
        provenance: Some(identity.clone()),
        reasoning_summary: None,
        provider_context: vec![crate::model::ProviderContextBlock {
            identity: identity.clone(),
            kind: OPENAI_CHAT_REASONING_CONTENT_KIND.into(),
            position: Some(0),
            data: json!("need to inspect the workspace first"),
            replay: crate::model::ReplayScope::ExactModel,
        }],
    });

    let converted = built_message(
        &message,
        Some(&identity),
        ChatReasoningReplay::ReasoningContent,
    )
    .unwrap();
    assert_eq!(
        converted
            .reasoning
            .map(|reasoning| reasoning.text)
            .as_deref(),
        Some("need to inspect the workspace first")
    );
    assert!(converted.content.is_none());
    let tool_calls = converted.tool_calls.expect("tool calls");
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(tool_calls[0].id, "call_1");
    assert_eq!(tool_calls[0].function.name, "bash");
}

// Covers: a host that refuses `reasoning_content` gets it, or loses the answer
// beside the thinking
// Owner: openai chat completions history conversion
#[test]
fn chat_handoff_puts_past_thinking_into_the_content() {
    let identity = ModelIdentity::new("mistral", "openai-chat-completions", "magistral");
    let thinking = json!({"type": "thinking", "thinking": [{"type": "text", "text": "plan"}]});
    for (content, expected) in [
        (
            vec![ContentBlock::Text("answer".into())],
            json!([thinking, {"type": "text", "text": "answer"}]),
        ),
        (Vec::new(), json!([thinking])),
    ] {
        let message = Message::assistant(crate::model::AssistantMessage {
            content,
            provenance: Some(identity.clone()),
            reasoning_summary: None,
            provider_context: vec![crate::model::ProviderContextBlock {
                identity: identity.clone(),
                kind: OPENAI_CHAT_REASONING_CONTENT_KIND.into(),
                position: Some(0),
                data: json!("plan"),
                replay: crate::model::ReplayScope::ExactModel,
            }],
        });
        let sent = built_message(&message, Some(&identity), ChatReasoningReplay::ThinkingPart);
        assert_eq!(
            serde_json::to_value(sent.unwrap()).unwrap(),
            json!({"role": "assistant", "content": expected})
        );
    }
}

// Covers: foreign targets must not receive raw reasoning_content
// Owner: openai chat completions history conversion
#[test]
fn chat_handoff_omits_reasoning_content_for_foreign_model() {
    let source = crate::model::ModelIdentity::new(
        "qwen-token-plan",
        "openai-chat-completions",
        "qwen3.8-max",
    );
    let target = crate::model::ModelIdentity::new("openrouter", "openai-chat-completions", "other");
    let message = Message::assistant(crate::model::AssistantMessage {
        content: vec![ContentBlock::Text("answer".into())],
        provenance: Some(source.clone()),
        reasoning_summary: None,
        provider_context: vec![crate::model::ProviderContextBlock {
            identity: source,
            kind: OPENAI_CHAT_REASONING_CONTENT_KIND.into(),
            position: Some(0),
            data: json!("private thoughts"),
            replay: crate::model::ReplayScope::ExactModel,
        }],
    });

    let converted = built_message(
        &message,
        Some(&target),
        ChatReasoningReplay::ReasoningContent,
    )
    .unwrap();
    assert!(converted.reasoning.is_none());
    assert_eq!(converted.content.unwrap().as_str().unwrap(), "answer");
}

// Covers: unknown chat replay kinds must fail instead of silent drop
// Owner: openai chat completions history conversion
#[test]
fn chat_handoff_rejects_unknown_replay_context_kinds() {
    let identity = crate::model::ModelIdentity::new(
        "qwen-token-plan",
        "openai-chat-completions",
        "qwen3.8-max",
    );
    let message = Message::assistant(crate::model::AssistantMessage {
        content: vec![ContentBlock::Text("answer".into())],
        provenance: Some(identity.clone()),
        reasoning_summary: None,
        provider_context: vec![crate::model::ProviderContextBlock {
            identity: identity.clone(),
            kind: "future_chat_kind".into(),
            position: Some(0),
            data: json!({"x": 1}),
            replay: crate::model::ReplayScope::ExactModel,
        }],
    });

    let err = match built_message(
        &message,
        Some(&identity),
        ChatReasoningReplay::ReasoningContent,
    ) {
        Ok(_) => panic!("expected unknown replay kind to fail"),
        Err(error) => error,
    };
    assert!(matches!(
        err,
        ModelError::InvalidResponse(message)
            if message.contains("future_chat_kind")
    ));
}

// Covers: DeepSeek V4 thinking mode 400s unless same-model tool-call turns
// always carry reasoning_content, including present-but-empty; other models
// and foreign targets keep the field omitted so strict hosts never see it
// Owner: openai chat completions history conversion
#[test]
fn chat_handoff_injects_empty_reasoning_content_for_same_model_tool_turns() {
    let identity = crate::model::ModelIdentity::new(
        "opencode-go",
        "openai-chat-completions",
        "deepseek-v4-pro",
    );
    let tool_call = || {
        vec![ContentBlock::ToolCall(ToolCall::new(
            "call_1".into(),
            "bash".into(),
            json!({"command": "pwd"}),
        ))]
    };

    let same_model_tool_turn = Message::assistant(crate::model::AssistantMessage {
        content: tool_call(),
        provenance: Some(identity.clone()),
        reasoning_summary: None,
        provider_context: Vec::new(),
    });
    let converted = built_message(
        &same_model_tool_turn,
        Some(&identity),
        ChatReasoningReplay::ReasoningContent,
    )
    .unwrap();
    assert_eq!(
        converted
            .reasoning
            .map(|reasoning| reasoning.text)
            .as_deref(),
        Some("")
    );

    let same_model_text_turn = Message::assistant(crate::model::AssistantMessage {
        content: vec![ContentBlock::Text("answer".into())],
        provenance: Some(identity.clone()),
        reasoning_summary: None,
        provider_context: Vec::new(),
    });
    let converted = built_message(
        &same_model_text_turn,
        Some(&identity),
        ChatReasoningReplay::ReasoningContent,
    )
    .unwrap();
    assert!(converted.reasoning.is_none());

    let non_deepseek =
        crate::model::ModelIdentity::new("opencode-go", "openai-chat-completions", "kimi-k2.7");
    let non_deepseek_tool_turn = Message::assistant(crate::model::AssistantMessage {
        content: tool_call(),
        provenance: Some(non_deepseek.clone()),
        reasoning_summary: None,
        provider_context: Vec::new(),
    });
    let converted = built_message(
        &non_deepseek_tool_turn,
        Some(&non_deepseek),
        ChatReasoningReplay::ReasoningContent,
    )
    .unwrap();
    assert!(converted.reasoning.is_none());

    let foreign_target =
        crate::model::ModelIdentity::new("openrouter", "openai-chat-completions", "other");
    let foreign_tool_turn = Message::assistant(crate::model::AssistantMessage {
        content: tool_call(),
        provenance: Some(identity),
        reasoning_summary: None,
        provider_context: Vec::new(),
    });
    let converted = built_message(
        &foreign_tool_turn,
        Some(&foreign_target),
        ChatReasoningReplay::ReasoningContent,
    )
    .unwrap();
    assert!(converted.reasoning.is_none());
}

// Covers: non-stream completions must capture reasoning for replay, whether it
// arrives as `reasoning_content` or as Mistral-style thinking content chunks
// Owner: openai chat completions response conversion
#[test]
fn convert_openai_response_captures_reasoning_content() {
    for message in [
        json!({"content": "done", "reasoning_content": "think first"}),
        json!({"content": [
            {"type": "thinking", "thinking": [{"type": "text", "text": "think first"}]},
            {"type": "text", "text": "done"}
        ]}),
    ] {
        let response: ChatResponse =
            serde_json::from_value(json!({"choices": [{"message": message}]})).unwrap();
        let finish = convert_openai_response(response, ChatToolCallPolicy::Strict).unwrap();
        assert_eq!(
            finish.reasoning.map(|reasoning| reasoning.text).as_deref(),
            Some("think first")
        );
        assert_eq!(
            finish.response,
            ModelResponse::Assistant(vec![ContentBlock::Text("done".into())])
        );
    }
}

#[test]
fn codex_handoff_restores_replay_item_position() {
    let source = crate::model::ModelIdentity::new("openai-codex", "openai-responses", "gpt-test");
    let message = Message::assistant(crate::model::AssistantMessage {
        content: vec![
            ContentBlock::Text("answer".into()),
            ContentBlock::ToolCall(ToolCall::new(
                "call_1".into(),
                "bash".into(),
                json!({"command": "pwd"}),
            )),
        ],
        provenance: Some(source.clone()),
        reasoning_summary: None,
        provider_context: vec![crate::model::ProviderContextBlock {
            identity: source.clone(),
            kind: "openai_response_output_item".into(),
            position: Some(0),
            data: json!({"type": "reasoning", "encrypted_content": "signed"}),
            replay: crate::model::ReplayScope::ExactModel,
        }],
    });

    let input = responses_items(&message, &source);

    assert_eq!(input[0]["type"], "reasoning");
    assert_eq!(input[1]["role"], "assistant");
    assert_eq!(input[2]["type"], "function_call");
}

// Covers: multiple positioned replay items must reconstruct the provider's
// original output order; stale original indexes inserted into the shorter
// lowered list strand reasoning items behind the tool call, which strict
// Responses gateways reject (opencode-go muse-spark tool loops: HTTP 500)
// Owner: OpenAI Responses history conversion
#[test]
fn codex_handoff_restores_original_order_for_multiple_replay_items() {
    let source = crate::model::ModelIdentity::new("opencode-go", "openai-responses", "muse-test");
    let reasoning = |position: usize, id: &str| crate::model::ProviderContextBlock {
        identity: source.clone(),
        kind: "openai_response_output_item".into(),
        position: Some(position),
        data: json!({"type": "reasoning", "id": id, "encrypted_content": "signed"}),
        replay: crate::model::ReplayScope::ExactModel,
    };
    let tool_call = |id: &str| {
        ContentBlock::ToolCall(ToolCall::new(
            id.into(),
            "fetch_content".into(),
            json!({"urls": ["https://example.com"]}),
        ))
    };

    struct Case {
        name: &'static str,
        content: Vec<ContentBlock>,
        provider_context: Vec<crate::model::ProviderContextBlock>,
        // (json pointer key, expected value) per wire item, in order
        expected: Vec<(&'static str, &'static str)>,
    }
    let cases = [
        // Original output: reasoning(0), reasoning(1), function_call(2).
        Case {
            name: "two reasoning items before a lone tool call",
            content: vec![tool_call("call_1")],
            provider_context: vec![reasoning(0, "rs_1"), reasoning(1, "rs_2")],
            expected: vec![("id", "rs_1"), ("id", "rs_2"), ("call_id", "call_1")],
        },
        // Original output: reasoning(0), function_call(1), reasoning(2),
        // function_call(3) - parallel calls with interleaved reasoning.
        Case {
            name: "reasoning interleaved between parallel tool calls",
            content: vec![tool_call("call_1"), tool_call("call_2")],
            provider_context: vec![reasoning(0, "rs_1"), reasoning(2, "rs_2")],
            expected: vec![
                ("id", "rs_1"),
                ("call_id", "call_1"),
                ("id", "rs_2"),
                ("call_id", "call_2"),
            ],
        },
    ];

    for case in cases {
        let message = Message::assistant(crate::model::AssistantMessage {
            content: case.content,
            provenance: Some(source.clone()),
            reasoning_summary: None,
            provider_context: case.provider_context,
        });
        let input = responses_items(&message, &source);
        let order = input
            .iter()
            .map(|item| {
                case.expected
                    .iter()
                    .map(|(key, _)| *key)
                    .find_map(|key| item.get(key).and_then(|value| value.as_str()))
                    .expect("wire item carries an id")
            })
            .collect::<Vec<_>>();
        let expected = case
            .expected
            .iter()
            .map(|(_, value)| *value)
            .collect::<Vec<_>>();
        assert_eq!(order, expected, "{}", case.name);
    }
}

#[test]
fn codex_remote_compaction_marker_replays_item_without_portable_text() {
    let source = crate::model::ModelIdentity::new("openai-codex", "openai-responses", "gpt-test");
    let message = Message::assistant(
        crate::model::AssistantMessage {
            content: Vec::new(),
            provenance: Some(source.clone()),
            reasoning_summary: None,
            provider_context: vec![crate::model::ProviderContextBlock {
                identity: source.clone(),
                kind: "openai_response_output_item".into(),
                position: Some(0),
                data: json!({"type": "compaction", "encrypted_content": "blob"}),
                replay: crate::model::ReplayScope::ExactModel,
            }],
        }
        .with_portable_fallback("portable summary"),
    );

    let exact = responses_items(&message, &source);
    let foreign = responses_items(
        &message,
        &crate::model::ModelIdentity::new("anthropic", "anthropic-messages", "claude-test"),
    );

    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0]["type"], "compaction");
    assert_eq!(exact[0]["encrypted_content"], "blob");
    assert_eq!(foreign.len(), 1);
    assert_eq!(foreign[0]["role"], "assistant");
    assert!(foreign[0]["content"]
        .as_str()
        .unwrap()
        .contains("portable summary"));
}

#[test]
fn codex_handoff_keeps_reasoning_native_or_uses_foreign_summary() {
    let source = crate::model::ModelIdentity::new("openai-codex", "openai-responses", "gpt-test");
    let message = Message::assistant(crate::model::AssistantMessage {
        content: vec![ContentBlock::Text("answer".into())],
        provenance: Some(source.clone()),
        reasoning_summary: Some("verified it".into()),
        provider_context: vec![crate::model::ProviderContextBlock {
            identity: source.clone(),
            kind: "openai_response_output_item".into(),
            position: None,
            data: json!({"type": "reasoning", "encrypted_content": "signed"}),
            replay: crate::model::ReplayScope::ExactModel,
        }],
    });

    let exact = responses_items(&message, &source);
    let foreign = responses_items(
        &message,
        &crate::model::ModelIdentity::new("anthropic", "anthropic-messages", "claude-test"),
    );

    assert!(exact
        .iter()
        .any(|item| item["encrypted_content"] == "signed"));
    assert!(!foreign
        .iter()
        .any(|item| item["encrypted_content"] == "signed"));
    assert!(foreign.iter().any(|item| {
        item.get("content")
            .and_then(|content| content.as_str())
            .is_some_and(|content| content.contains("<reasoning_summary>"))
    }));
}

// Covers: async-accepted tool calls stamp `"async": true` on replayed
// function_call input items for the matching target and drop it for a foreign
// target.
// Owner: OpenAI Responses history conversion
#[test]
fn codex_handoff_replays_async_true_only_for_matching_target() {
    let source =
        crate::model::ModelIdentity::new("openai-codex", "openai-responses", "gpt-6-astra");
    let message = Message::assistant(crate::model::AssistantMessage {
        content: vec![ContentBlock::ToolCall(ToolCall {
            execution: rho_sdk::tool::ToolExecutionMode::Async,
            ..ToolCall::new("call_1".into(), "one_agent".into(), json!({}))
        })],
        provenance: Some(source.clone()),
        reasoning_summary: None,
        provider_context: Vec::new(),
    });

    let exact = responses_items(&message, &source);
    let foreign = responses_items(
        &message,
        &crate::model::ModelIdentity::new("anthropic", "anthropic-messages", "claude-test"),
    );

    let exact_call = exact
        .iter()
        .find(|item| item["type"] == "function_call")
        .expect("matching target keeps the function_call");
    assert_eq!(exact_call["async"], true);
    let foreign_call = foreign
        .iter()
        .find(|item| item["type"] == "function_call")
        .expect("foreign target still lowers the portable call");
    assert!(foreign_call.get("async").is_none());
}
