use pretty_assertions::assert_eq;
use rho_protocol::{
    CompactionCounts, CompactionId, ToolCallUpdate, TurnError, TurnErrorKind, TurnId,
};

use super::*;

// Covers: a turn's events fold into the text `read` pages through: chunks
// of one reply join, a tool call's updates land on its line, a completed
// compaction, as a replay sends it alone, notes its counts, and a turn that
// failed says so. What a bot sent reads with its call, unless left out, and a
// read from a message starts right at it.
// Owner: session-control read.
#[test]
fn a_turn_reads_as_who_said_what() {
    let tool = |id: &str, title: Option<&str>, status, sent: Option<&str>| {
        SessionEvent::ToolCall(Box::new(ToolCallUpdate {
            id: ToolCallId::new(id),
            title: title.map(str::to_owned),
            kind: None,
            status,
            raw_input: sent.map(|text| serde_json::json!({ "text": text })),
            content: None,
            locations: None,
            display: None,
        }))
    };
    let mut transcript = Transcript::default();
    for event in [
        SessionEvent::UserMessage {
            message: MessageId::new("u"),
            content: vec![ContentBlock::Text {
                text: "list files".into(),
            }],
            steer: None,
        },
        SessionEvent::AgentMessageChunk {
            message: MessageId::new("a"),
            text: "Look".into(),
        },
        SessionEvent::AgentMessageChunk {
            message: MessageId::new("a"),
            text: "ing.".into(),
        },
        tool(
            "ls",
            Some("ls"),
            Some(ToolStatus::InProgress),
            /*sent*/ None,
        ),
        tool(
            "ls",
            /*title*/ None,
            Some(ToolStatus::Completed),
            /*sent*/ None,
        ),
        tool(
            "post",
            Some("message_channel"),
            /*status*/ None,
            /*sent*/ None,
        ),
        tool(
            "post",
            /*title*/ None,
            Some(ToolStatus::Completed),
            Some("Two files, é."),
        ),
        SessionEvent::UserMessage {
            message: MessageId::new("next"),
            content: vec![ContentBlock::Text {
                text: "thanks".into(),
            }],
            steer: None,
        },
        SessionEvent::Compaction {
            id: CompactionId::new("saved-compaction"),
            status: CompactionStatus::Completed {
                counts: CompactionCounts {
                    previous_messages: 263,
                    current_messages: 65,
                    previous_tokens: 247_276,
                    current_tokens: 54_798,
                    cost_usd_micros: None,
                },
            },
        },
        SessionEvent::TurnEnded {
            turn: TurnId::new("t1"),
            outcome: TurnOutcome::Failed {
                error: TurnError {
                    kind: TurnErrorKind::Provider,
                    message: "the provider failed".into(),
                },
            },
        },
    ] {
        transcript.push(&event);
    }

    assert_eq!(
        transcript.text(),
        "[user]\nlist files\n\n[assistant]\nLooking.\n\n[tool] ls (completed)\n\n\
         [tool] message_channel (completed)\n\n[posted]\nTwo files, é.\n\n[user]\nthanks\n\n\
         [context compacted: 263 → 65 messages, 247276 → 54798 tokens]\n\n\
         [the turn failed: the provider failed]"
    );
    let post = transcript.start_of("post").unwrap();
    let posted: String = transcript.text().chars().skip(post).collect();
    assert!(posted.starts_with("[posted]\nTwo files, é."), "{posted}");
    let next = transcript.start_of("ext").unwrap();
    let next: String = transcript.text().chars().skip(next).collect();
    assert!(next.starts_with("[user]\nthanks"), "{next}");
    assert_eq!(transcript.start_of("u"), Some(0));
    assert_eq!(transcript.start_of("gone"), None);
    transcript.leave_out_posts();
    assert!(!transcript.text().contains("Two files"));
}
