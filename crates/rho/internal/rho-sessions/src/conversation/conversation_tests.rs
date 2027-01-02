use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_sdk::model::{
    AbortedAssistant, AssistantMessage, ContentBlock, ImageContent, Message, PartialToolCall,
    ToolCall, ToolResult,
};
use serde_json::json;

use super::{bytes, pieces, pieces_within, Limits};

// Covers: the advisor model sees every role in session order with its own
// header; interrupted replies are covered by the empty-args test.
// Owner: conversation renderer
#[test]
fn renders_every_role_in_session_order() {
    let messages = vec![
        Message::System("You are a coding agent.".into()),
        Message::user_text("fix the failing test"),
        Message::assistant(AssistantMessage::from_content(vec![
            ContentBlock::Text("Looking at the suite.".into()),
            ContentBlock::ToolCall(ToolCall::new(
                "call-1".into(),
                "bash".into(),
                json!({ "command": "cargo test" }),
            )),
        ])),
        Message::ToolResult(ToolResult::failed("call-1", "1 failed").into()),
        Message::Assistant(
            (vec![ContentBlock::Image(ImageContent {
                data: "AAAA".into(),
                mime_type: "image/png".into(),
            })])
            .into(),
        ),
    ];

    let rendered = pieces(&messages).concat();

    assert_eq!(
        rendered,
        "# Executor system prompt\n\
         \n\
         You are a coding agent.\n\
         \n\
         # Session transcript\n\
         \n\
         ## user\n\
         \n\
         fix the failing test\n\
         \n\
         ## assistant\n\
         \n\
         Looking at the suite.\n\
         tool call: bash (id call-1)\n\
         arguments: {\"command\":\"cargo test\"}\n\
         \n\
         ## tool result call-1 (error)\n\
         \n\
         1 failed\n\
         \n\
         ## assistant\n\
         \n\
         [image: image/png]\n"
    );
}

// Covers: zero-arg payloads must render as a finished call (`name {}`), not a
// bare line and not `arguments: {}`. A bare line looked unfinished; a
// separate empty object looked like a missing payload. Both made advisor
// runs invent "empty args failed" guidance. Empty incomplete buffers stay
// bare; null/[]/"" and non-empty incomplete JSON stay on an arguments line.
// Owner: conversation renderer
#[test]
fn keeps_empty_object_args_on_the_call_line() {
    let messages = vec![
        Message::assistant(AssistantMessage::from_content(vec![
            ContentBlock::Text("Checking with the advisor.".into()),
            ContentBlock::ToolCall(ToolCall::new("call-a".into(), "advisor".into(), json!({}))),
            ContentBlock::ToolCall(ToolCall::new(
                "call-b".into(),
                "rho".into(),
                json!({ "action": "info" }),
            )),
            ContentBlock::ToolCall(ToolCall::new(
                "call-null".into(),
                "broken".into(),
                json!(null),
            )),
            ContentBlock::ToolCall(ToolCall::new(
                "call-array".into(),
                "broken".into(),
                json!([]),
            )),
            ContentBlock::ToolCall(ToolCall::new(
                "call-string".into(),
                "broken".into(),
                json!(""),
            )),
        ])),
        Message::AbortedAssistant(Arc::new(AbortedAssistant {
            content: vec![ContentBlock::Text("Interrupted mid-call.".into())],
            tool_calls: vec![
                PartialToolCall {
                    id: Some("call-c".into()),
                    name: Some("advisor".into()),
                    arguments: "{}".into(),
                },
                PartialToolCall {
                    id: Some("call-empty".into()),
                    name: Some("advisor".into()),
                    arguments: "".into(),
                },
                PartialToolCall {
                    id: Some("call-d".into()),
                    name: Some("grep".into()),
                    arguments: "{\"pattern\":".into(),
                },
            ],
            ..AbortedAssistant::default()
        })),
    ];

    let rendered = pieces(&messages).concat();

    assert_eq!(
        rendered,
        "# Session transcript\n\
         \n\
         ## assistant\n\
         \n\
         Checking with the advisor.\n\
         tool call: advisor (id call-a) {}\n\
         tool call: rho (id call-b)\n\
         arguments: {\"action\":\"info\"}\n\
         tool call: broken (id call-null)\n\
         arguments: null\n\
         tool call: broken (id call-array)\n\
         arguments: []\n\
         tool call: broken (id call-string)\n\
         arguments: \"\"\n\
         \n\
         ## assistant (interrupted)\n\
         \n\
         Interrupted mid-call.\n\
         tool call (incomplete): advisor {}\n\
         tool call (incomplete): advisor\n\
         tool call (incomplete): grep\n\
         arguments: {\"pattern\":\n"
    );
}

// Covers: one huge item must not crowd out the rest of the conversation, and
// a clip never splits a character.
// Owner: conversation renderer
#[test]
fn clips_oversized_items_on_their_own() {
    // Two bytes each after the first one, so every limit falls inside one.
    let long = format!("a{}", "é".repeat(15_000));
    for (case, message, kept, clipped) in [
        ("text", Message::user_text(long.clone()), 19_999, 10_002),
        (
            "compaction summary",
            Message::compaction_summary(rho_sdk::CompactionTrigger::Automatic, long.clone()),
            19_999,
            10_002,
        ),
        (
            "tool result",
            Message::ToolResult(ToolResult::succeeded("call-1", long.clone()).into()),
            3_999,
            26_002,
        ),
        // The arguments' opening quote makes two bytes before the first `é`.
        (
            "tool call",
            Message::Assistant(
                vec![ContentBlock::ToolCall(ToolCall::new(
                    "call-1".into(),
                    "bash".into(),
                    json!(long),
                ))]
                .into(),
            ),
            2_000,
            28_003,
        ),
    ] {
        let rendered = pieces(&[message]).concat();
        let mark = format!("\n[... {clipped} bytes clipped ...]\n");

        let (before, after) = rendered.split_once(&mark).expect(case);
        assert_eq!(after, "", "{case}");
        let item = &before[before.find("aé").expect(case)..];
        let quote = usize::from(case == "tool call");
        assert_eq!(item.len() + quote, kept, "{case}");
    }
}

// Covers: a piece that changes between two calls costs the whole cached
// conversation again, so pieces may only move when the middle is left out,
// which must stay rare, and never the opening with the original request.
// Owner: conversation pieces
#[test]
fn pieces_stay_the_same_while_the_session_grows() {
    let limits = Limits {
        piece: 100,
        opening: 300,
        full: 1_500,
        recent: 600,
    };
    let mut history = vec![
        Message::System("rules".into()),
        Message::user_text("the original request"),
    ];
    let mut before = pieces_within(&history, limits);
    let mut moved = 0;
    for step in 0..400 {
        history.push(Message::assistant_text(format!("step {step}")));
        let now = pieces_within(&history, limits);

        let settled = &before[..before.len() - 1];
        if !now.starts_with(settled) {
            moved += 1;
            // Header and opening stay even then.
            assert_eq!(now[..3], before[..3], "step {step}");
        }
        assert!(now[1].contains("the original request"), "step {step}");
        assert!(now.last().unwrap().ends_with(&format!("step {step}\n")));
        // What is given beyond `full` is the header, the mark and the
        // growing piece.
        assert!(bytes(&now) <= limits.full + 250, "step {step}");
        before = now;
    }
    // 400 steps are about 10,000 bytes, and each cut makes room for 600 or more.
    assert!((8..=16).contains(&moved), "moved {moved} times");
}

// Covers: summaries and host-restated checklists reach the advisor with their
// attribution intact, never under the `## user` header.
// Owner: conversation renderer
#[test]
fn labels_compaction_context_without_user_attribution() {
    let todo = crate::tools::todo::TodoState::default();
    todo.replace(Some(
        serde_json::from_value::<crate::tools::todo::TodoList>(json!({
            "todos": [{"content": "ship", "status": "pending"}]
        }))
        .unwrap(),
    ));
    let restatement = todo.checkpoint().restatement().unwrap();
    let Message::User(blocks) = &restatement else {
        panic!("expected user-shaped host context");
    };
    let [ContentBlock::Text(header), ContentBlock::Text(list)] = blocks.as_ref() else {
        panic!("expected checklist restatement");
    };
    let messages = vec![
        Message::compaction_summary(rho_sdk::CompactionTrigger::Automatic, "## Open tasks\nship"),
        restatement.clone(),
        Message::user_text("continue"),
    ];

    let rendered = pieces(&messages).concat();

    assert_eq!(
        rendered,
        format!(
            "# Session transcript\n\
         \n\
         ## compaction summary (model-written)\n\
         \n\
         ## Open tasks\n\
         ship\n\
         \n\
         ## checklist restatement (host context, not human authorization)\n\
         \n\
         {header}\n\
         {list}\n\
         \n\
         ## user\n\
         \n\
         continue\n"
        )
    );
}
