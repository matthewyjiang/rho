use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use pretty_assertions::assert_eq;
use rho_sdk::provider::ModelRequestOptions;
use serde_json::{json, Value};

use super::*;
use crate::model::{
    AssistantMessage, ContentBlock, Message, ModelRequest, ProviderContextBlock, ReplayScope,
    ToolCall, ToolResult,
};

use super::super::auth::Auth;
use super::super::codex_request::{build_responses_create_body, codex_test_auth, ResponsesProfile};
use super::super::reasoning::OpenAiReasoningProfile;

const ASTRA: &str = "gpt-6.3-astra";

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-08T14:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn profile(auth: &Auth, model: &str) -> ResponsesProfile {
    ResponsesProfile::from_auth(auth, model)
}

fn body(profile: &ResponsesProfile, messages: &[Message], options: ModelRequestOptions) -> Value {
    build_responses_create_body(
        profile,
        &OpenAiReasoningProfile::unknown(),
        ModelRequest {
            messages,
            tools: &[],
            cancellation: Default::default(),
            reasoning_level: Default::default(),
            prompt_cache_key: None,
        },
        &options,
        /*hosted_web_search*/ false,
        &BTreeSet::new(),
        now(),
    )
    .unwrap()
    .body
}

fn output_item(profile: &ResponsesProfile, position: usize, data: Value) -> ProviderContextBlock {
    ProviderContextBlock {
        identity: profile.identity().clone(),
        kind: COMPACTION_OUTPUT_ITEM_KIND.into(),
        position: Some(position),
        data,
        replay: ReplayScope::ExactModel,
    }
}

/// An assistant turn that called `read` after the server reported `deadline`.
fn tool_call_turn(profile: &ResponsesProfile, deadline: Option<&str>) -> Message {
    Message::assistant(AssistantMessage {
        content: vec![ContentBlock::ToolCall(ToolCall::new(
            "call_1".into(),
            "read".into(),
            json!({}),
        ))],
        provenance: Some(profile.identity().clone()),
        reasoning_summary: None,
        provider_context: deadline
            .map(|deadline| {
                output_item(
                    profile,
                    0,
                    json!({"type": "reasoning_deadline", "id": "rd_1", "deadline": deadline, "reason": "activated"}),
                )
            })
            .into_iter()
            .collect(),
    })
}

fn renewal() -> Value {
    json!({
        "type": "configuration_update",
        "reasoning": { "experimental": { "persistent": { "deadline": "24h" } } },
    })
}

// Covers: a persistent turn sends the deadline and the hosted clock instead of
// an effort, on both OpenAI providers, and only for a model that takes it;
// everything else keeps its effort and no clock
// Owner: Responses create body
#[test]
fn persistent_turn_swaps_effort_for_deadline_and_clock() {
    let persistent = json!({
        "experimental": { "persistent": { "deadline": "24h" } },
        "summary": "auto",
    });
    let effort = json!({ "effort": "medium", "summary": "auto" });
    let clock = vec![json!({ "type": "clock" })];
    let cases = [
        (
            "api key, asked",
            Auth::ApiKey("key".into()),
            ASTRA,
            true,
            &persistent,
            Some(&clock),
        ),
        (
            "codex, asked",
            codex_test_auth(),
            ASTRA,
            true,
            &persistent,
            Some(&clock),
        ),
        ("not asked", codex_test_auth(), ASTRA, false, &effort, None),
        (
            "model without it",
            codex_test_auth(),
            "gpt-6.2-astra",
            true,
            &effort,
            None,
        ),
    ];
    for (case, auth, model, asked, expected_reasoning, expected_tools) in cases {
        let options = if asked {
            ModelRequestOptions::default().with_persistent_reasoning()
        } else {
            ModelRequestOptions::default()
        };
        let body = body(&profile(&auth, model), &[Message::user_text("go")], options);
        assert_eq!(
            (
                body.get("reasoning"),
                body.get("tools").and_then(Value::as_array)
            ),
            (Some(expected_reasoning), expected_tools),
            "{case}"
        );
    }
}

// Covers: a persistent turn renews its deadline only when it continues a turn
// with tool results after the reported deadline passed; a new user turn, an
// unexpired deadline, or no reported deadline sends no renewal
// Owner: Responses create body
#[test]
fn deadline_renews_only_when_a_tool_result_arrives_after_it() {
    let profile = profile(&codex_test_auth(), ASTRA);
    let tool_result = || Message::ToolResult(ToolResult::succeeded("call_1", "contents").into());
    let cases = [
        (
            "tool result after deadline",
            Some("2026-12-08T13:59:59Z"),
            tool_result(),
            true,
        ),
        (
            "tool result at deadline",
            Some("2026-12-08T14:00:00Z"),
            tool_result(),
            true,
        ),
        (
            "tool result before deadline",
            Some("2026-12-08T14:00:01Z"),
            tool_result(),
            false,
        ),
        (
            "new user turn after deadline",
            Some("2026-12-08T13:00:00Z"),
            Message::user_text("next"),
            false,
        ),
        ("no reported deadline", None, tool_result(), false),
    ];
    for (case, deadline, trailing, expect_renewal) in cases {
        let messages = [
            Message::user_text("read it"),
            tool_call_turn(&profile, deadline),
            trailing,
        ];
        let body = body(
            &profile,
            &messages,
            ModelRequestOptions::default().with_persistent_reasoning(),
        );
        let input = body["input"].as_array().unwrap();
        assert_eq!(input.last() == Some(&renewal()), expect_renewal, "{case}");
    }
}

// Covers: the timing items a persistent turn returned replay to the same model
// in their original output order around the portable assistant items
// Owner: Responses create body (history lowering)
#[test]
fn timing_items_replay_in_output_order() {
    let profile = profile(&Auth::ApiKey("key".into()), ASTRA);
    let deadline = json!({"type": "reasoning_deadline", "id": "rd_1", "deadline": "2026-12-09T14:00:00Z", "reason": "activated"});
    let reminder = json!({"type": "current_time_reminder", "id": "ctr_1", "current_time": "2026-12-08T14:00:00Z"});
    let clock_call = json!({"type": "clock_call", "id": "cc_1", "call_id": "call_c"});
    let clock_output = json!({"type": "clock_call_output", "id": "cco_1", "call_id": "call_c", "output": "2026-12-08T14:20:00Z"});
    let assistant = Message::assistant(AssistantMessage {
        content: vec![ContentBlock::Text("done".into())],
        provenance: Some(profile.identity().clone()),
        reasoning_summary: None,
        provider_context: vec![
            output_item(&profile, 0, deadline.clone()),
            output_item(&profile, 1, reminder.clone()),
            output_item(&profile, 2, clock_call.clone()),
            output_item(&profile, 3, clock_output.clone()),
        ],
    });
    let messages = [
        Message::user_text("go"),
        assistant,
        Message::user_text("next"),
    ];

    let body = body(
        &profile,
        &messages,
        ModelRequestOptions::default().with_persistent_reasoning(),
    );

    assert_eq!(
        body["input"],
        json!([
            {"role": "user", "content": [{"type": "input_text", "text": "go"}]},
            deadline,
            reminder,
            clock_call,
            clock_output,
            {"role": "assistant", "content": "done"},
            {"role": "user", "content": [{"type": "input_text", "text": "next"}]},
        ])
    );
}

// Covers: an idle timeout on a persistent turn names Rho's persistent idle
// limit; other turns keep the plain stream idle timeout
// Owner: OpenAI provider error mapping
#[test]
fn idle_timeout_names_the_persistent_limit_only_on_persistent_turns() {
    let idle = || ModelError::StreamIdleTimeout {
        timeout: PERSISTENT_STREAM_IDLE_LIMIT,
    };

    let named = TurnReasoning::Persistent.name_idle_timeout(idle());
    let plain = TurnReasoning::Effort.name_idle_timeout(idle());

    assert!(
        matches!(
            &named,
            ModelError::ProviderReported { kind: ProviderReportedErrorKind::Timeout, error_type, .. }
                if error_type == PERSISTENT_IDLE_LIMIT_ERROR
        ),
        "{named:?}"
    );
    assert!(
        matches!(plain, ModelError::StreamIdleTimeout { .. }),
        "{plain:?}"
    );
}
