use std::collections::BTreeSet;

use super::*;
use crate::model::Message;

// Covers: Codex model switches preserve encrypted native context on repeated
// sends and report no omissions; the recorded effort is a provider note.
// Owner: provider request contract, through the same omission gate used by hosts.
#[test]
fn codex_model_switch_preserves_native_context_on_repeated_sends() {
    use crate::model::{AssistantMessage, ProviderContextBlock};
    use rho_sdk::model::handoff::{report_message_omissions, HandoffReport};

    for (source_model, target_model) in [
        ("gpt-5.6-sol", "gpt-6-astra"),
        ("gpt-6-astra", "gpt-5.6-sol"),
        ("gpt-6.1-sol", "gpt-6-astra"),
    ] {
        let source = ModelIdentity::new("openai-codex", "openai-responses", source_model);
        let target = ModelIdentity::new("openai-codex", "openai-responses", target_model);
        for native_item in [
            json!({"type": "compaction", "encrypted_content": "compacted-history"}),
            json!({"type": "reasoning", "id": "rs_1", "encrypted_content": "signed"}),
        ] {
            let mut provider_context =
                super::super::configuration_update::reasoning_effort_context(&source, "high")
                    .into_iter()
                    .collect::<Vec<_>>();
            provider_context.push(ProviderContextBlock {
                identity: source.clone(),
                kind: "openai_response_output_item".into(),
                position: Some(0),
                data: native_item.clone(),
                replay: crate::protocol::openai_responses::output_item_replay_scope(
                    "openai-codex",
                    &native_item,
                ),
            });
            let mut history = vec![Message::assistant(AssistantMessage {
                content: Vec::new(),
                provenance: Some(source.clone()),
                reasoning_summary: Some(
                    "portable summary when native context cannot replay".into(),
                ),
                provider_context,
            })];
            let stored = history.clone();

            for prompt in ["continue", "next message"] {
                history.push(Message::user_text(prompt));
                let report = report_message_omissions(&history, &target);
                pretty_assertions::assert_eq!(report, HandoffReport::default());
                let body = build_codex_responses_body(
                    &target.model,
                    ModelRequest {
                        messages: &history,
                        tools: &[],
                        cancellation: Default::default(),
                        reasoning_level: Default::default(),
                        prompt_cache_key: None,
                    },
                )
                .unwrap()
                .json();
                let input = body["input"].as_array().unwrap();
                pretty_assertions::assert_eq!(input.first(), Some(&native_item));
                pretty_assertions::assert_eq!(input.len(), history.len());
                pretty_assertions::assert_eq!(&history[..stored.len()], stored.as_slice());
            }
        }
    }
}

// Covers: fast mode sends the priority service tier only to codex models that
// support it
// Owner: codex request body
#[tokio::test]
async fn priority_service_tier_is_sent_only_for_fast_capable_codex_models() {
    for (model, expected) in [
        ("gpt-6.3-astra", Some("priority")),
        ("gpt-6.2-astra", Some("priority")),
        ("gpt-6.2-sol", Some("priority")),
        ("gpt-6-astra", Some("priority")),
        ("gpt-6.1-sol", Some("priority")),
        ("gpt-6.1-terra", Some("priority")),
        ("gpt-6-sol", Some("priority")),
        ("gpt-6-luna", Some("priority")),
        ("gpt-5.3-codex-spark", None),
    ] {
        let body = build_codex_responses_body_with_tier(
            model,
            ModelRequest {
                messages: &[Message::user_text("hello")],
                tools: &[],
                cancellation: Default::default(),
                reasoning_level: Default::default(),
                prompt_cache_key: None,
            },
            Some(ServiceTier::Priority),
            /*hosted_web_search*/ true,
        )
        .unwrap()
        .json();

        assert_eq!(
            body.get("service_tier").and_then(Value::as_str),
            expected,
            "{model}"
        );
    }
}

#[tokio::test]
async fn priority_service_tier_is_limited_to_codex_auth() {
    let request = ModelRequest {
        messages: &[Message::user_text("hello")],
        tools: &[],
        cancellation: Default::default(),
        reasoning_level: Default::default(),
        prompt_cache_key: None,
    };
    let profile = ResponsesProfile::from_auth(&Auth::ApiKey("key".into()), "gpt-5.5");

    let body = build_responses_create_body(
        &profile,
        &OpenAiReasoningProfile::unknown(),
        request,
        &ModelRequestOptions::default().with_service_tier(ServiceTier::Priority),
        /*hosted_web_search*/ true,
        &BTreeSet::new(),
    )
    .unwrap()
    .body
    .json();

    assert!(body.get("service_tier").is_none());
}

#[tokio::test]
async fn gpt56_codex_models_use_standard_wire_contract() {
    for model in ["gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna"] {
        let profile = ResponsesProfile::from_auth(&codex_test_auth(), model);
        assert_eq!(profile.contract(), ResponsesWireContract::CodexStandard);

        let body = build_codex_responses_body(
            model,
            ModelRequest {
                messages: &[
                    Message::System("follow the repository instructions".into()),
                    Message::user_text("hello"),
                ],
                tools: &[ToolSpec {
                    name: "bash".into(),
                    description: "run a command".into(),
                    input_schema: json!({"type": "object"}),
                }],
                cancellation: Default::default(),
                reasoning_level: Default::default(),
                prompt_cache_key: None,
            },
        )
        .unwrap()
        .json();

        assert_eq!(
            body["instructions"], "follow the repository instructions",
            "{model} keeps instructions top-level"
        );
        assert_eq!(
            body["parallel_tool_calls"], true,
            "{model} enables parallel tools"
        );
        assert_eq!(
            body.get("include"),
            Some(&json!(["reasoning.encrypted_content"])),
            "{model} includes encrypted reasoning"
        );
        assert!(
            body.get("reasoning")
                .and_then(|value| value.get("context"))
                .is_none(),
            "{model} does not set lite reasoning context"
        );
        assert!(body["tools"].is_array(), "{model} keeps tools top-level");
        assert!(
            body["input"]
                .as_array()
                .expect("standard contract must serialize input as an array")
                .iter()
                .all(|item| item.get("type").and_then(Value::as_str) != Some("additional_tools")),
            "{model} does not nest tools in input"
        );
    }
}

#[tokio::test]
async fn standard_requests_keep_hosted_web_search_tool() {
    let body = build_codex_responses_body(
        "gpt-5.5",
        ModelRequest {
            messages: &[Message::user_text("find current docs")],
            tools: &[ToolSpec {
                name: "web_search".into(),
                description: "search the web".into(),
                input_schema: json!({"type": "object"}),
            }],
            cancellation: Default::default(),
            reasoning_level: Default::default(),
            prompt_cache_key: None,
        },
    )
    .unwrap()
    .json();

    assert_eq!(
        body["tools"],
        json!([{"type": "web_search", "external_web_access": true}])
    );
    assert_eq!(body["tool_choice"], "auto");
}

#[tokio::test]
async fn standard_requests_keep_function_web_search_when_hosted_disabled() {
    let body = build_codex_responses_body_with_tier(
        "gpt-5.5",
        ModelRequest {
            messages: &[Message::user_text("find current docs")],
            tools: &[ToolSpec {
                name: "web_search".into(),
                description: "search the web".into(),
                input_schema: json!({"type": "object"}),
            }],
            cancellation: Default::default(),
            reasoning_level: Default::default(),
            prompt_cache_key: None,
        },
        /* service_tier */ None,
        /*hosted_web_search*/ false,
    )
    .unwrap()
    .json();

    assert_eq!(
        body["tools"],
        json!([{
            "type": "function",
            "name": "web_search",
            "description": "search the web",
            "parameters": {"type": "object"},
            "strict": null,
        }])
    );
}

// Covers: Codex and API-key requests must keep their distinct Responses wire contracts.
// Owner: OpenAI Responses request lowering
#[tokio::test]
async fn standard_create_wire_contract_is_auth_flavor_specific() {
    struct Case {
        name: &'static str,
        auth: Auth,
        expected_strict: Value,
        expected_parallel_tool_calls: Option<Value>,
    }

    let cases = [
        Case {
            name: "api key",
            auth: Auth::ApiKey("key".into()),
            expected_strict: json!(false),
            expected_parallel_tool_calls: None,
        },
        Case {
            name: "Codex",
            auth: codex_test_auth(),
            expected_strict: Value::Null,
            expected_parallel_tool_calls: Some(json!(true)),
        },
    ];
    let messages = [Message::user_text("hello")];
    let tools = [ToolSpec {
        name: "bash".into(),
        description: "run a command".into(),
        input_schema: json!({"type": "object"}),
    }];
    let expected_include = json!(["reasoning.encrypted_content"]);

    for case in cases {
        let profile = ResponsesProfile::from_auth(&case.auth, "gpt-5.4");
        let body = build_responses_create_body(
            &profile,
            &OpenAiReasoningProfile::unknown(),
            ModelRequest {
                messages: &messages,
                tools: &tools,
                cancellation: Default::default(),
                reasoning_level: Default::default(),
                prompt_cache_key: None,
            },
            &ModelRequestOptions::default(),
            /*hosted_web_search*/ true,
            &BTreeSet::new(),
        )
        .unwrap()
        .body
        .json();

        assert_eq!(
            body["tools"][0].get("strict").cloned(),
            Some(case.expected_strict),
            "{} function tool strictness",
            case.name
        );
        assert_eq!(
            body.get("include"),
            Some(&expected_include),
            "{} reasoning include",
            case.name
        );
        assert_eq!(
            body.get("parallel_tool_calls").cloned(),
            case.expected_parallel_tool_calls,
            "{} parallel tool policy",
            case.name
        );
    }
}

#[tokio::test]
async fn compact_body_omits_stream_tools_and_tool_policy_fields() {
    let tools = [ToolSpec {
        name: "bash".into(),
        description: "run a command".into(),
        input_schema: json!({"type": "object"}),
    }];
    let request = ModelRequest {
        messages: &[
            Message::System("be helpful".into()),
            Message::user_text("hello"),
        ],
        tools: &tools,
        cancellation: Default::default(),
        reasoning_level: Default::default(),
        prompt_cache_key: Some("session-1"),
    };

    let standard = ResponsesProfile::from_auth(&Auth::ApiKey("key".into()), "gpt-5.4");
    let standard_body = build_responses_compact_body(
        &standard,
        &OpenAiReasoningProfile::unknown(),
        request.clone(),
    )
    .unwrap()
    .json();
    assert_compact_body_omits_tool_fields(&standard_body);
    assert!(standard_body["input"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item.get("type").and_then(Value::as_str) != Some("compaction_trigger")));
    assert_eq!(standard_body["prompt_cache_key"], "session-1");
    assert_eq!(standard_body["store"], false);
    assert!(standard_body.get("include").is_none());
    assert!(standard_body.get("instructions").is_some());

    let codex = ResponsesProfile::from_auth(&codex_test_auth(), "gpt-5.6-sol");
    let codex_body =
        build_responses_compact_body(&codex, &OpenAiReasoningProfile::unknown(), request)
            .unwrap()
            .json();
    assert_compact_body_omits_tool_fields(&codex_body);
    assert!(codex_body.get("instructions").is_some());
    assert!(codex_body
        .get("reasoning")
        .and_then(|value| value.get("context"))
        .is_none());
}

fn assert_compact_body_omits_tool_fields(body: &Value) {
    assert!(body.get("stream").is_none());
    assert!(body.get("tools").is_none());
    assert!(body.get("additional_tools").is_none());
    assert!(body.get("tool_choice").is_none());
    assert!(body.get("parallel_tool_calls").is_none());
}

// Covers: `"async": true` is advertised only for a GPT-6 family model plus a
// declared function tool; hosted web_search never gets the flag.
// Owner: OpenAI Responses request lowering
#[test]
fn async_tools_are_advertised_only_when_supported_and_declared() {
    struct Case {
        name: &'static str,
        model: &'static str,
        tool_name: &'static str,
        async_tools: BTreeSet<String>,
        hosted_web_search: bool,
        expect_async: bool,
        expect_hosted: bool,
    }
    let function = |name: &str| ToolSpec {
        name: name.into(),
        description: "run".into(),
        input_schema: json!({"type": "object"}),
    };
    let cases = [
        Case {
            name: "astra plus declared",
            model: "gpt-6-astra",
            tool_name: "one_agent",
            async_tools: BTreeSet::from(["one_agent".into()]),
            hosted_web_search: true,
            expect_async: true,
            expect_hosted: false,
        },
        Case {
            name: "astra plus undeclared",
            model: "gpt-6-astra",
            tool_name: "one_agent",
            async_tools: BTreeSet::new(),
            hosted_web_search: true,
            expect_async: false,
            expect_hosted: false,
        },
        Case {
            name: "gpt-6.1-terra plus declared",
            model: "gpt-6.1-terra",
            tool_name: "one_agent",
            async_tools: BTreeSet::from(["one_agent".into()]),
            hosted_web_search: true,
            expect_async: true,
            expect_hosted: false,
        },
        Case {
            name: "gpt-5.6-terra plus declared",
            model: "gpt-5.6-terra",
            tool_name: "one_agent",
            async_tools: BTreeSet::from(["one_agent".into()]),
            hosted_web_search: true,
            expect_async: false,
            expect_hosted: false,
        },
        Case {
            name: "gpt-5.5 plus declared",
            model: "gpt-5.5",
            tool_name: "one_agent",
            async_tools: BTreeSet::from(["one_agent".into()]),
            hosted_web_search: true,
            expect_async: false,
            expect_hosted: false,
        },
        Case {
            name: "hosted web_search never",
            model: "gpt-6-astra",
            tool_name: "web_search",
            async_tools: BTreeSet::from(["web_search".into()]),
            hosted_web_search: true,
            expect_async: false,
            expect_hosted: true,
        },
    ];

    for case in cases {
        let profile = ResponsesProfile::from_auth(&codex_test_auth(), case.model);
        let tools = [function(case.tool_name)];
        let body = build_responses_create_body(
            &profile,
            &OpenAiReasoningProfile::unknown(),
            ModelRequest {
                messages: &[Message::user_text("hello")],
                tools: &tools,
                cancellation: Default::default(),
                reasoning_level: Default::default(),
                prompt_cache_key: None,
            },
            &ModelRequestOptions::default(),
            case.hosted_web_search,
            &case.async_tools,
        )
        .unwrap()
        .body
        .json();
        let tool = &body["tools"][0];
        if case.expect_hosted {
            assert_eq!(tool["type"], "web_search", "{}", case.name);
        } else {
            assert_eq!(tool["type"], "function", "{}", case.name);
            assert_eq!(tool["name"], case.tool_name, "{}", case.name);
        }
        assert_eq!(
            tool.get("async") == Some(&json!(true)),
            case.expect_async,
            "{}",
            case.name
        );
    }
}

// Covers: a GPT-6 system prompt outside `input`, which OpenAI bills in full on
// every step, or placed differently when compacting, which misses the cache.
// Owner: OpenAI Responses request lowering
#[test]
fn gpt6_system_prompt_leads_the_cached_input() {
    let request = ModelRequest {
        messages: &[
            Message::System("be careful".into()),
            Message::user_text("hello"),
        ],
        tools: &[],
        cancellation: Default::default(),
        reasoning_level: Default::default(),
        prompt_cache_key: None,
    };
    let custom_host =
        ResponsesProfile::from_optional_auth(None, "openai/gpt-6.3-astra", "my-proxy");
    let codex = ResponsesProfile::from_auth(&codex_test_auth(), "gpt-6.3-astra");
    for profile in [custom_host, codex] {
        let reasoning = OpenAiReasoningProfile::unknown();
        let created = build_responses_create_body(
            &profile,
            &reasoning,
            request.clone(),
            &ModelRequestOptions::default(),
            /*hosted_web_search*/ false,
            &BTreeSet::new(),
        )
        .unwrap()
        .body
        .json();
        let compacted = build_compaction_trigger_body(&profile, &reasoning, request.clone())
            .unwrap()
            .json();
        for body in [created, compacted] {
            assert_eq!(body["instructions"], "");
            assert_eq!(body["input"][0]["role"], "developer");
            assert_eq!(body["input"][0]["content"][0]["text"], "be careful");
            assert_eq!(body["input"][1]["role"], "user");
        }
    }
}
