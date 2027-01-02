use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::{
    protocol::anthropic_messages::AnthropicOutputConfig,
    provider_backend::{ContentBlock, Message, ToolCall, ToolSpec},
    reasoning::ReasoningLevel,
};

fn test_provider(model: &str) -> AnthropicProvider {
    let mut provider = AnthropicProvider::new(model.into(), "test-key".into());
    provider.api_base = "https://example.test/v1".into();
    provider
}

fn test_provider_with_capabilities(
    model: &str,
    capabilities: &serde_json::Value,
) -> AnthropicProvider {
    test_provider(model).with_thinking(thinking::ThinkingSource::from_capabilities(
        model,
        capabilities,
    ))
}

fn adaptive_capabilities() -> serde_json::Value {
    json!({
        "thinking": {
            "supported": true,
            "types": {
                "adaptive": {"supported": true},
                "enabled": {"supported": false}
            }
        },
        "effort": {
            "supported": true,
            "low": {"supported": true},
            "medium": {"supported": true},
            "high": {"supported": true},
            "xhigh": {"supported": true},
            "max": {"supported": true}
        }
    })
}

fn enabled_capabilities() -> serde_json::Value {
    json!({
        "thinking": {
            "supported": true,
            "types": {
                "adaptive": {"supported": false},
                "enabled": {"supported": true}
            }
        }
    })
}

fn request_body(
    provider: &AnthropicProvider,
    reasoning_level: ReasoningLevel,
) -> Result<AnthropicRequest, ModelError> {
    let messages = [Message::user_text("hello")];
    provider.request_body(
        ModelRequest {
            messages: &messages,
            tools: &[],
            cancellation: Default::default(),
            reasoning_level,
            prompt_cache_key: None,
        },
        false,
    )
}

#[test]
fn request_body_serializes_messages_tools_and_stream_flag() {
    let provider = test_provider_with_capabilities("claude-sonnet-4-5", &json!({}));
    let body = provider
        .request_body(
            ModelRequest {
                messages: &[
                    Message::System("system prompt".into()),
                    Message::User(vec![ContentBlock::Text("hello".into())].into()),
                    Message::Assistant(
                        (vec![ContentBlock::ToolCall(ToolCall::new(
                            "toolu_1".into(),
                            "bash".into(),
                            json!({"command":"pwd"}),
                        ))])
                        .into(),
                    ),
                ],
                tools: &[ToolSpec {
                    name: "bash".into(),
                    description: "run command".into(),
                    input_schema: json!({"type":"object"}),
                }],
                cancellation: Default::default(),
                reasoning_level: ReasoningLevel::Off,
                prompt_cache_key: Some("ignored"),
            },
            true,
        )
        .unwrap();

    let value = serde_json::to_value(body).unwrap();
    assert_eq!(value["model"], "claude-sonnet-4-5");
    assert_eq!(value["max_tokens"], DEFAULT_MAX_TOKENS);
    assert_eq!(value["system"][0]["text"], "system prompt");
    assert_eq!(
        value["system"][0]["cache_control"],
        json!({"type":"ephemeral"})
    );
    assert_eq!(value["stream"], true);
    assert_eq!(value["tools"][0]["name"], "bash");
    assert_eq!(
        value["tools"][0]["cache_control"],
        json!({"type":"ephemeral"})
    );
    assert!(value.get("cache_control").is_none());
    assert!(value.get("prompt_cache_key").is_none());
    assert_eq!(value["messages"][1]["content"][0]["type"], "tool_use");
    assert_eq!(
        value["messages"][0]["content"][0]["cache_control"],
        json!({"type":"ephemeral"})
    );
}

#[test]
fn adaptive_thinking_uses_output_effort_without_a_token_budget() {
    let provider = test_provider_with_capabilities("claude-opus-5", &adaptive_capabilities());

    let body = request_body(&provider, ReasoningLevel::Medium).unwrap();
    let value = serde_json::to_value(&body).unwrap();

    assert_eq!(body.max_tokens, DEFAULT_MAX_TOKENS);
    assert_eq!(
        body.thinking,
        Some(AnthropicThinkingConfig::Adaptive {
            display: "summarized"
        })
    );
    assert_eq!(
        body.output_config,
        Some(AnthropicOutputConfig { effort: "medium" })
    );
    assert_eq!(
        value["thinking"],
        json!({"type": "adaptive", "display": "summarized"})
    );
    assert_eq!(value["output_config"], json!({"effort": "medium"}));
    assert!(value["thinking"].get("budget_tokens").is_none());
}

// Covers: a history reasoning shift on Fable 5.1 keeps the prefix
// output_config and sends an effort-only system message before the next turn
// Owner: anthropic request body cache breakpoints
#[test]
fn fable_5_1_history_reasoning_shift_keeps_prefix_output_config() {
    let provider = test_provider_with_capabilities("claude-fable-5-1", &adaptive_capabilities());
    let body = provider
        .request_body(
            ModelRequest {
                messages: &[
                    Message::user_text("plan this"),
                    Message::assistant_text("1. export"),
                    Message::ReasoningShift(crate::model::ReasoningShift {
                        from: ReasoningLevel::High,
                        to: ReasoningLevel::Low,
                    }),
                    Message::user_text("summarize"),
                ],
                tools: &[],
                cancellation: Default::default(),
                reasoning_level: ReasoningLevel::Low,
                prompt_cache_key: Some("rho:session"),
            },
            false,
        )
        .unwrap();
    assert_eq!(
        body.output_config,
        Some(AnthropicOutputConfig { effort: "high" })
    );
    let value = serde_json::to_value(&body).unwrap();
    assert_eq!(
        value["messages"][2],
        json!({
            "role": "system",
            "content": [],
            "output_config": {"effort": "low"}
        })
    );
}

// Covers: a shift between two user-role entries that merge into one Anthropic
// turn places its marker before that turn instead of past it, so the prefix
// keeps its output_config rather than restarting
// Owner: anthropic request body cache breakpoints
#[test]
fn reasoning_shift_inside_a_merged_user_turn_marks_that_turn() {
    let provider = test_provider_with_capabilities("claude-fable-5-1", &adaptive_capabilities());
    let body = provider
        .request_body(
            ModelRequest {
                messages: &[
                    Message::user_text("plan this"),
                    Message::assistant_text("1. export"),
                    Message::user_text("summarize"),
                    Message::ReasoningShift(crate::model::ReasoningShift {
                        from: ReasoningLevel::High,
                        to: ReasoningLevel::Low,
                    }),
                    Message::BoundaryInput(
                        vec![ContentBlock::Text("process exited".into())].into(),
                    ),
                ],
                tools: &[],
                cancellation: Default::default(),
                reasoning_level: ReasoningLevel::Low,
                prompt_cache_key: Some("rho:session"),
            },
            false,
        )
        .unwrap();

    assert_eq!(
        body.output_config,
        Some(AnthropicOutputConfig { effort: "high" })
    );
    let value = serde_json::to_value(&body).unwrap();
    let roles = value["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["role"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(roles, ["user", "assistant", "system", "user"]);
    assert_eq!(
        value["messages"][2]["output_config"],
        json!({"effort": "low"})
    );
    assert_eq!(value["messages"][3]["content"].as_array().unwrap().len(), 2);
}

#[test]
fn provider_context_replay_follows_effective_thinking_mode() {
    let adaptive = AnthropicThinkingConfig::Adaptive {
        display: "summarized",
    };
    let disabled = AnthropicThinkingConfig::Disabled;

    assert!(matches!(
        provider_context_replay(Some(&adaptive)),
        ProviderContextReplay::Enabled
    ));
    assert!(matches!(
        provider_context_replay(Some(&disabled)),
        ProviderContextReplay::Disabled
    ));
    assert!(matches!(
        provider_context_replay(None),
        ProviderContextReplay::Disabled
    ));
}

#[test]
fn unknown_model_rejects_requested_reasoning_instead_of_omitting_thinking() {
    let provider = test_provider("claude-opus-5");

    assert!(matches!(
        request_body(&provider, ReasoningLevel::Medium),
        Err(ModelError::UnsupportedReasoning { .. })
    ));
    let body = request_body(&provider, ReasoningLevel::Off).unwrap();
    assert_eq!(body.thinking, None);
    assert_eq!(body.output_config, None);
}

#[test]
fn legacy_thinking_still_reserves_answer_tokens() {
    let provider = test_provider_with_capabilities("claude-sonnet-4-5", &enabled_capabilities());

    let body = request_body(&provider, ReasoningLevel::Medium).unwrap();

    assert_eq!(body.max_tokens, DEFAULT_MAX_TOKENS);
    assert_eq!(
        body.thinking,
        Some(AnthropicThinkingConfig::Enabled {
            budget_tokens: DEFAULT_MAX_TOKENS - ANTHROPIC_ANSWER_RESERVE_TOKENS,
        })
    );
    assert_eq!(body.output_config, None);
}

// Covers: the cache write lands on the shared transcript; raising review
// reasoning changes thinking or effort, so that is not a guaranteed cache hit
// Owner: anthropic request body cache breakpoints
#[test]
fn two_stage_bodies_mark_shared_transcript_and_keep_screen_thinking_cheap() {
    let marker = Some(AnthropicCacheControl::ephemeral());
    let cases = [
        (
            "claude-opus-4-8",
            adaptive_capabilities(),
            Some(AnthropicThinkingConfig::Adaptive {
                display: "summarized",
            }),
            Some(AnthropicThinkingConfig::Adaptive {
                display: "summarized",
            }),
            Some(AnthropicOutputConfig { effort: "low" }),
            Some(AnthropicOutputConfig { effort: "high" }),
        ),
        (
            "claude-haiku-4-5",
            enabled_capabilities(),
            Some(AnthropicThinkingConfig::Enabled {
                budget_tokens: 2_048,
            }),
            Some(AnthropicThinkingConfig::Enabled {
                budget_tokens: DEFAULT_MAX_TOKENS.saturating_sub(ANTHROPIC_ANSWER_RESERVE_TOKENS),
            }),
            None,
            None,
        ),
    ];

    for (model, capabilities, screen_thinking, review_thinking, screen_effort, review_effort) in
        cases
    {
        let provider = test_provider_with_capabilities(model, &capabilities);
        let screen = two_stage_request_body(&provider, "screen", ReasoningLevel::Low);
        let review = two_stage_request_body(&provider, "review", ReasoningLevel::High);

        assert_eq!(screen.system, review.system, "{model} system");
        let screen_user = user_text_blocks(&screen);
        let review_user = user_text_blocks(&review);
        assert_eq!(
            screen_user[0],
            ("shared transcript", marker.as_ref()),
            "{model} screen transcript"
        );
        assert_eq!(
            review_user[0],
            ("shared transcript", marker.as_ref()),
            "{model} review transcript"
        );
        assert_eq!(screen_user[1], ("screen", None), "{model} screen suffix");
        assert_eq!(review_user[1], ("review", None), "{model} review suffix");
        assert_eq!(screen.thinking, screen_thinking, "{model} screen thinking");
        assert_eq!(review.thinking, review_thinking, "{model} review thinking");
        assert_eq!(screen.output_config, screen_effort, "{model} screen effort");
        assert_eq!(review.output_config, review_effort, "{model} review effort");
        assert!(
            screen.thinking != review.thinking || screen.output_config != review.output_config,
            "{model} raised review reasoning must change wire thinking or effort"
        );
    }
}

fn two_stage_request_body(
    provider: &AnthropicProvider,
    instruction: &str,
    reasoning_level: ReasoningLevel,
) -> AnthropicRequest {
    let messages = [
        Message::System("classifier".into()),
        Message::User(
            vec![
                ContentBlock::Text("shared transcript".into()),
                ContentBlock::Text(instruction.into()),
            ]
            .into(),
        ),
    ];
    provider
        .request_body(
            ModelRequest {
                messages: &messages,
                tools: &[],
                cancellation: Default::default(),
                reasoning_level,
                prompt_cache_key: None,
            },
            false,
        )
        .unwrap()
}

// Covers: a catalog hydrate that raises max_tokens must not rewrite the
// thinking budget that sits next to the cached message prefix.
// Owner: anthropic request body cache breakpoints
#[test]
fn thinking_budget_stays_latched_when_max_tokens_hydrates() {
    let mut provider =
        test_provider_with_capabilities("claude-sonnet-4-5", &enabled_capabilities());
    let first = request_body(&provider, ReasoningLevel::Medium).unwrap();
    provider.set_max_tokens_override(32_000);
    let second = request_body(&provider, ReasoningLevel::Medium).unwrap();

    assert_eq!(first.max_tokens, DEFAULT_MAX_TOKENS);
    assert_eq!(second.max_tokens, 32_000);
    assert_eq!(first.thinking, second.thinking);
    assert_eq!(
        first.thinking,
        Some(AnthropicThinkingConfig::Enabled {
            budget_tokens: DEFAULT_MAX_TOKENS - ANTHROPIC_ANSWER_RESERVE_TOKENS,
        })
    );
}

// Covers: a hydrate that lowers max_tokens below the latched ceiling must
// shrink the budget, or budget_tokens >= max_tokens is a 400.
// Owner: anthropic request body thinking budget
#[test]
fn thinking_budget_shrinks_when_max_tokens_hydrates_lower() {
    let mut provider =
        test_provider_with_capabilities("claude-sonnet-4-5", &enabled_capabilities());
    provider.set_max_tokens_override(32_000);
    request_body(&provider, ReasoningLevel::Max).unwrap();
    provider.set_max_tokens_override(8_192);
    let lowered = request_body(&provider, ReasoningLevel::Max).unwrap();

    assert_eq!(
        (lowered.max_tokens, lowered.thinking),
        (
            8_192,
            Some(AnthropicThinkingConfig::Enabled {
                budget_tokens: 8_192 - ANTHROPIC_ANSWER_RESERVE_TOKENS,
            })
        )
    );
}

// Covers: with neither catalog hydrated, first-party Anthropic must size
// max_tokens for always-thinking models while hosted adapters stay small.
// Owner: anthropic request body max_tokens fallback
#[test]
fn cold_catalog_max_tokens_depends_on_provider_construction() {
    let provider_models_cache = tempfile::tempdir().unwrap();
    let models_dev_cache = tempfile::tempdir().unwrap();
    let cold_max_tokens = |provider: AnthropicProvider| {
        crate::model::provider_models::with_provider_models_cache_dir_for_tests(
            provider_models_cache.path().to_path_buf(),
            || {
                crate::model::models_dev::with_models_dev_cache_dir_for_tests(
                    models_dev_cache.path().to_path_buf(),
                    || provider.max_tokens(),
                )
            },
        )
    };
    let first_party = AnthropicProvider::new_with_identity(
        "claude-opus-5-5".into(),
        "key".into(),
        provider_client(),
        "https://example.test/v1".into(),
        "anthropic",
    );
    let hosted = AnthropicProvider::new_with_identity(
        "minimax-m3".into(),
        "key".into(),
        provider_client(),
        "https://example.test/v1".into(),
        "minimax",
    );

    assert_eq!(
        (cold_max_tokens(first_party), cold_max_tokens(hosted)),
        (ANTHROPIC_COLD_CATALOG_MAX_TOKENS, DEFAULT_MAX_TOKENS)
    );
}

// Covers: the prior user write and the newest tool result are both marked and
// a trailing per-request text suffix stays unmarked; 20 new tool-result blocks
// must not leave the prior write outside every lookback window.
// Owner: anthropic request body cache breakpoints
#[test]
fn tool_result_turn_marks_prior_write_and_newest_result() {
    let marker = Some(AnthropicCacheControl::ephemeral());
    for new_blocks in [2, 20] {
        let body = tool_result_request_body(new_blocks);
        let mut expected_tail = (1..=new_blocks)
            .map(|index| AnthropicContentBlock::ToolResult {
                tool_use_id: format!("toolu_{index}"),
                content: index.to_string().into(),
                is_error: false,
                cache_control: if index == new_blocks {
                    marker.clone()
                } else {
                    None
                },
            })
            .collect::<Vec<_>>();
        expected_tail.push(AnthropicContentBlock::Text {
            text: "suffix".into(),
            cache_control: None,
        });

        assert_eq!(
            body.messages[0].content,
            [AnthropicContentBlock::Text {
                text: "first turn".into(),
                cache_control: marker.clone(),
            }],
            "{new_blocks} new blocks"
        );
        assert_eq!(
            body.messages.last().expect("tool-result user turn").content,
            expected_tail,
            "{new_blocks} new blocks"
        );
    }
}

fn tool_result_request_body(tool_results: usize) -> AnthropicRequest {
    let provider = test_provider_with_capabilities("claude-sonnet-4-5", &json!({}));
    let mut messages = vec![
        Message::User(vec![ContentBlock::Text("first turn".into())].into()),
        Message::Assistant(vec![ContentBlock::Text("ok".into())].into()),
    ];
    messages.extend((1..=tool_results).map(|index| {
        Message::ToolResult(
            (rho_sdk::model::ToolResult::succeeded(format!("toolu_{index}"), index.to_string()))
                .into(),
        )
    }));
    messages.push(Message::User(
        vec![ContentBlock::Text("suffix".into())].into(),
    ));
    provider
        .request_body(
            ModelRequest {
                messages: &messages,
                tools: &[],
                cancellation: Default::default(),
                reasoning_level: ReasoningLevel::Off,
                prompt_cache_key: None,
            },
            false,
        )
        .unwrap()
}

fn user_text_blocks(body: &AnthropicRequest) -> [(&str, Option<&AnthropicCacheControl>); 2] {
    match body.messages[0].content.as_slice() {
        [AnthropicContentBlock::Text {
            text: first,
            cache_control: first_cache,
        }, AnthropicContentBlock::Text {
            text: second,
            cache_control: second_cache,
        }] => [
            (first.as_str(), first_cache.as_ref()),
            (second.as_str(), second_cache.as_ref()),
        ],
        other => panic!("expected two user text blocks, got {other:?}"),
    }
}

// Covers: Anthropic rejects top-level schema composition and untyped roots, so
// tool schemas drop top-level oneOf/anyOf/allOf (nested ones stay) and the root
// is always typed object
// Owner: anthropic request body tool schemas
#[test]
fn request_body_sanitizes_tool_schemas_for_anthropic() {
    let provider = test_provider_with_capabilities("claude-sonnet-5", &json!({}));
    let nullable_value = json!({"anyOf": [{"type": "string"}, {"type": "null"}]});
    let cases = [
        (
            "top-level composition stripped",
            json!({
                "type": "object",
                "properties": {"path": {"type": "string"}, "value": nullable_value},
                "anyOf": [{"required": ["path"]}, {"required": ["value"]}],
                "oneOf": [{"type": "object"}],
                "allOf": [{"type": "object"}]
            }),
            json!({
                "type": "object",
                "properties": {"path": {"type": "string"}, "value": nullable_value}
            }),
        ),
        (
            "pure composition gets typed",
            json!({
                "oneOf": [
                    {
                        "type": "object",
                        "properties": {"action": {"const": "validate"}, "file": {"type": "string"}},
                        "required": ["action", "file"]
                    },
                    {
                        "type": "object",
                        "properties": {"action": {"const": "run"}, "plan_id": {"type": "string"}},
                        "required": ["action", "plan_id"]
                    }
                ]
            }),
            json!({"type": "object"}),
        ),
        (
            "non-object root forced to object",
            json!({"type": "string", "properties": {"path": {"type": "string"}}}),
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        ),
    ];

    for (case, input_schema, expected) in cases {
        let body = provider
            .request_body(
                ModelRequest {
                    messages: &[Message::user_text("hello")],
                    tools: &[ToolSpec {
                        name: "tool".into(),
                        description: "tool".into(),
                        input_schema,
                    }],
                    cancellation: Default::default(),
                    reasoning_level: ReasoningLevel::Off,
                    prompt_cache_key: None,
                },
                false,
            )
            .unwrap();
        let value = serde_json::to_value(body).unwrap();
        assert_eq!(value["tools"][0]["input_schema"], expected, "{case}");
    }
}
