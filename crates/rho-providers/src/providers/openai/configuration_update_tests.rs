use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::*;
use crate::model::{
    AssistantMessage, ContentBlock, Message, ModelIdentity, ModelRequest, ProviderContextBlock,
    ToolCall, ToolResult,
};
use crate::protocol::openai_responses::ResponsesBody;
use crate::reasoning::ReasoningLevel;

use super::super::auth::Auth;
use super::super::codex_request::{
    build_responses_compact_body, build_responses_create_body, codex_test_auth,
    ResponsesCreateBody, ResponsesProfile,
};
use super::super::reasoning::OpenAiReasoningProfile;

fn identity_for(model: &str) -> ModelIdentity {
    ResponsesProfile::from_auth(&codex_test_auth(), model)
        .identity()
        .clone()
}

fn effort_block(identity: &ModelIdentity, effort: &str) -> ProviderContextBlock {
    ProviderContextBlock {
        identity: identity.clone(),
        kind: REASONING_EFFORT_NOTE.into(),
        position: None,
        data: json!(effort),
        replay: crate::model::ReplayScope::Never,
    }
}

fn assistant_text(identity: &ModelIdentity, text: &str, effort: Option<&str>) -> Message {
    Message::assistant(AssistantMessage {
        content: vec![ContentBlock::Text(text.into())],
        provenance: Some(identity.clone()),
        reasoning_summary: None,
        provider_context: effort
            .map(|effort| vec![effort_block(identity, effort)])
            .unwrap_or_default(),
    })
}

fn assistant_tool_call(identity: &ModelIdentity, effort: &str) -> Message {
    Message::assistant(AssistantMessage {
        content: vec![ContentBlock::ToolCall(ToolCall::new(
            "call_1".into(),
            "read".into(),
            json!({}),
        ))],
        provenance: Some(identity.clone()),
        reasoning_summary: None,
        provider_context: vec![effort_block(identity, effort)],
    })
}

fn request<'a>(messages: &'a [Message], level: ReasoningLevel) -> ModelRequest<'a> {
    ModelRequest {
        messages,
        tools: &[],
        cancellation: Default::default(),
        reasoning_level: level,
        prompt_cache_key: None,
    }
}

fn create_body(model: &str, messages: &[Message], level: ReasoningLevel) -> ResponsesCreateBody {
    let profile = ResponsesProfile::from_auth(&codex_test_auth(), model);
    build_responses_create_body(
        &profile,
        &OpenAiReasoningProfile::unknown(),
        request(messages, level),
        &rho_sdk::provider::ModelRequestOptions::default(),
        /*hosted_web_search*/ true,
        &std::collections::BTreeSet::new(),
    )
    .expect("create body")
}

fn compact_body(model: &str, messages: &[Message], level: ReasoningLevel) -> ResponsesBody {
    let profile = ResponsesProfile::from_auth(&codex_test_auth(), model);
    build_responses_compact_body(
        &profile,
        &OpenAiReasoningProfile::unknown(),
        request(messages, level),
    )
    .expect("compact body")
}

fn user_item(text: &str) -> Value {
    json!({"role":"user","content":[{"type":"input_text","text":text}]})
}

fn assistant_item(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}

fn update_item(effort: &str) -> Value {
    json!({"type":"configuration_update","reasoning":{"effort":effort}})
}

fn assert_no_adjacent_updates(input: &[InputItem]) {
    assert!(
        !has_adjacent_configuration_updates(input),
        "configuration_update items must be followed by a real input item: {input:?}"
    );
}

// Covers: GPT-6 create bodies freeze prefix effort and insert configuration_update
// Owner: openai configuration_update lowering
#[test]
fn gpt6_create_bodies_preserve_prefix_effort() {
    let astra = identity_for("gpt-6-astra");
    struct Case {
        name: &'static str,
        messages: Vec<Message>,
        level: ReasoningLevel,
        expected_effort: &'static str,
        expected_in_force: &'static str,
        expected_input: Vec<Value>,
    }

    let cases = [
        Case {
            name: "update before trailing user when level changes",
            messages: vec![
                Message::user_text("one"),
                assistant_text(&astra, "two", Some("low")),
                Message::user_text("three"),
            ],
            level: ReasoningLevel::High,
            expected_effort: "low",
            expected_in_force: "high",
            expected_input: vec![
                user_item("one"),
                assistant_item("two"),
                update_item("high"),
                user_item("three"),
            ],
        },
        Case {
            name: "legacy effort kind still anchors resumed sessions",
            messages: vec![
                Message::user_text("one"),
                Message::assistant(AssistantMessage {
                    content: vec![ContentBlock::Text("two".into())],
                    provenance: Some(astra.clone()),
                    reasoning_summary: None,
                    provider_context: vec![ProviderContextBlock {
                        identity: astra.clone(),
                        kind: "openai_reasoning_effort".into(),
                        position: None,
                        data: json!("low"),
                        replay: crate::model::ReplayScope::ExactModel,
                    }],
                }),
                Message::user_text("three"),
            ],
            level: ReasoningLevel::High,
            expected_effort: "low",
            expected_in_force: "high",
            expected_input: vec![
                user_item("one"),
                assistant_item("two"),
                update_item("high"),
                user_item("three"),
            ],
        },
        Case {
            name: "no update when unchanged",
            messages: vec![
                Message::user_text("one"),
                assistant_text(&astra, "two", Some("low")),
                Message::user_text("three"),
            ],
            level: ReasoningLevel::Low,
            expected_effort: "low",
            expected_in_force: "low",
            expected_input: vec![user_item("one"), assistant_item("two"), user_item("three")],
        },
        Case {
            name: "update before trailing tool-result batch",
            messages: vec![
                Message::user_text("read it"),
                assistant_tool_call(&astra, "low"),
                Message::ToolResult(ToolResult::succeeded("call_1", "contents").into()),
            ],
            level: ReasoningLevel::High,
            expected_effort: "low",
            expected_in_force: "high",
            expected_input: vec![
                user_item("read it"),
                json!({
                    "type": "function_call",
                    "call_id": "call_1",
                    "name": "read",
                    "arguments": "{}",
                }),
                update_item("high"),
                json!({
                    "type": "function_call_output",
                    "call_id": "call_1",
                    "output": "contents",
                }),
            ],
        },
        Case {
            name: "historical updates replay at original positions",
            messages: vec![
                Message::user_text("one"),
                assistant_text(&astra, "two", Some("low")),
                Message::user_text("three"),
                assistant_text(&astra, "four", Some("high")),
                Message::user_text("five"),
            ],
            level: ReasoningLevel::High,
            expected_effort: "low",
            expected_in_force: "high",
            expected_input: vec![
                user_item("one"),
                assistant_item("two"),
                update_item("high"),
                user_item("three"),
                assistant_item("four"),
                user_item("five"),
            ],
        },
        Case {
            name: "no records uses current level and emits no updates",
            messages: vec![
                Message::user_text("one"),
                assistant_text(&astra, "two", None),
                Message::user_text("three"),
            ],
            level: ReasoningLevel::High,
            expected_effort: "high",
            expected_in_force: "high",
            expected_input: vec![user_item("one"), assistant_item("two"), user_item("three")],
        },
        Case {
            name:
                "history ending on assistant emits no trailing update and keeps baseline in force",
            messages: vec![
                Message::user_text("one"),
                assistant_text(&astra, "two", Some("low")),
            ],
            level: ReasoningLevel::High,
            expected_effort: "low",
            expected_in_force: "low",
            expected_input: vec![user_item("one"), assistant_item("two")],
        },
    ];

    for case in cases {
        let created = create_body("gpt-6-astra", &case.messages, case.level);
        let input = created.body.input();
        assert_no_adjacent_updates(input);
        assert_eq!(
            created.body.json()["reasoning"]["effort"],
            case.expected_effort,
            "{}",
            case.name
        );
        assert_eq!(
            created.in_force_effort.as_deref(),
            Some(case.expected_in_force),
            "{}",
            case.name
        );
        assert_eq!(input, case.expected_input, "{}", case.name);
    }
}

// Covers: pre-GPT-6 models keep request-level effort on the current turn
// Owner: openai configuration_update lowering
#[test]
fn pre_gpt6_create_body_follows_current_level_without_updates() {
    let gpt55 = identity_for("gpt-5.5");
    let messages = [
        Message::user_text("one"),
        assistant_text(&gpt55, "two", Some("low")),
        Message::user_text("three"),
    ];
    let created = create_body("gpt-5.5", &messages, ReasoningLevel::High);
    let input = created.body.input();
    assert_eq!(created.body.json()["reasoning"]["effort"], "high");
    assert_eq!(created.in_force_effort.as_deref(), Some("high"));
    assert!(input.iter().all(|item| !is_configuration_update_item(item)));
    assert_eq!(
        input,
        vec![user_item("one"), assistant_item("two"), user_item("three")]
    );
}

// Covers: the prefix anchor is never `none` (gpt-6-sol and gpt-6-luna ignore
// updates from it live) and an omitted Off effort travels as the model
// default, so GPT-6 effort changes stay on configuration_update
// Owner: openai configuration_update lowering
#[test]
fn gpt6_anchor_avoids_none_and_carries_omitted_effort_as_default() {
    let sol = identity_for("gpt-6-sol");
    let cases = [
        (
            "none history then high",
            "none",
            ReasoningLevel::High,
            "medium",
            vec![
                update_item("none"),
                user_item("one"),
                assistant_item("two"),
                update_item("high"),
                user_item("three"),
            ],
        ),
        (
            "high history then omitted off",
            "high",
            ReasoningLevel::Off,
            "high",
            vec![
                user_item("one"),
                assistant_item("two"),
                update_item("medium"),
                user_item("three"),
            ],
        ),
    ];
    for (name, recorded, level, expected_effort, expected_input) in cases {
        let messages = [
            Message::user_text("one"),
            assistant_text(&sol, "two", Some(recorded)),
            Message::user_text("three"),
        ];
        let created = create_body("gpt-6-sol", &messages, level);
        assert_eq!(
            created.body.json()["reasoning"]["effort"],
            expected_effort,
            "{name}"
        );
        assert_eq!(
            created.body.json()["input"],
            json!(expected_input),
            "{name}"
        );
    }
}

// Covers: compact rejects configuration_update, so it never emits those items
// Owner: openai configuration_update lowering
#[test]
fn compact_body_omits_configuration_update_even_when_create_would_emit() {
    let astra = identity_for("gpt-6-astra");
    let messages = [
        Message::user_text("one"),
        assistant_text(&astra, "two", Some("low")),
        Message::user_text("three"),
    ];
    let compact = compact_body("gpt-6-astra", &messages, ReasoningLevel::High);
    let input = compact.input();
    assert_eq!(compact.json()["reasoning"]["effort"], "high");
    assert!(input.iter().all(|item| !is_configuration_update_item(item)));
    assert_eq!(
        input,
        vec![user_item("one"), assistant_item("two"), user_item("three")]
    );
}

// Covers: a cancelled partial turn retains its in-force effort without adding
// context to a request that produced no persistable assistant state.
// Owner: OpenAI stream event lowering
#[test]
fn effort_context_precedes_first_retainable_stream_event() {
    let mut events = Vec::new();
    let mut collect = |event| {
        events.push(event);
        Ok(())
    };
    let mut on_event = Some(
        &mut collect as &mut (dyn FnMut(ModelEvent) -> Result<(), crate::model::ModelError> + Send),
    );
    let mut emitted = false;

    forward_with_reasoning_effort(
        ModelEvent::ReasoningDelta("hidden".into()),
        Some("high"),
        &mut emitted,
        &mut on_event,
    )
    .unwrap();
    assert!(!emitted);
    forward_with_reasoning_effort(
        ModelEvent::OutputDelta("partial".into()),
        Some("high"),
        &mut emitted,
        &mut on_event,
    )
    .unwrap();
    forward_with_reasoning_effort(
        ModelEvent::OutputDelta(" tail".into()),
        Some("high"),
        &mut emitted,
        &mut on_event,
    )
    .unwrap();

    assert_eq!(
        events,
        vec![
            ModelEvent::ReasoningDelta("hidden".into()),
            ModelEvent::ProviderContext {
                kind: REASONING_EFFORT_NOTE.into(),
                position: None,
                data: json!("high"),
                replay: crate::model::ReplayScope::Never,
            },
            ModelEvent::OutputDelta("partial".into()),
            ModelEvent::OutputDelta(" tail".into()),
        ]
    );
}

// Covers: API-key Responses identity also records and freezes prefix effort
// Owner: openai configuration_update lowering
#[test]
fn api_key_gpt6_create_body_emits_configuration_update() {
    let profile = ResponsesProfile::from_auth(&Auth::ApiKey("key".into()), "gpt-6-astra");
    let identity = profile.identity().clone();
    let messages = [
        Message::user_text("one"),
        assistant_text(&identity, "two", Some("medium")),
        Message::user_text("three"),
    ];
    let body = build_responses_create_body(
        &profile,
        &OpenAiReasoningProfile::unknown(),
        request(&messages, ReasoningLevel::Max),
        &rho_sdk::provider::ModelRequestOptions::default(),
        /*hosted_web_search*/ true,
        &std::collections::BTreeSet::new(),
    )
    .unwrap();
    assert_eq!(body.body.json()["reasoning"]["effort"], "medium");
    assert_eq!(body.in_force_effort.as_deref(), Some("max"));
    assert_eq!(
        body.body.json()["input"],
        json!([
            user_item("one"),
            assistant_item("two"),
            update_item("max"),
            user_item("three"),
        ])
    );
}
