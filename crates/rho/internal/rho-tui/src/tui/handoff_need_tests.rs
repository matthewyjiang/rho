use pretty_assertions::assert_eq;
use rho_protocol::{
    AgentRuntime, CompactionCounts, CompactionId, CompactionStatus, ContextHandoff, HandoffSide,
    MessageId, ModelRef, SessionEvent,
};

use super::HandoffNeed;

fn prompt() -> SessionEvent {
    SessionEvent::UserMessage {
        message: MessageId::new("u1"),
        content: Vec::new(),
        steer: None,
    }
}

fn reply() -> SessionEvent {
    SessionEvent::AgentMessageChunk {
        message: MessageId::new("a1"),
        text: "done".into(),
    }
}

fn handoff(id: &str) -> SessionEvent {
    let side = HandoffSide::new(
        AgentRuntime::Rho,
        Some(ModelRef {
            provider: "openai".into(),
            model: "gpt-a".into(),
        }),
    );
    SessionEvent::Handoff {
        compaction: CompactionId::new(id),
        handoff: Box::new(ContextHandoff::new(side.clone(), side)),
    }
}

fn compaction(id: &str, status: CompactionStatus) -> SessionEvent {
    SessionEvent::Compaction {
        id: CompactionId::new(id),
        status,
    }
}

fn completed() -> CompactionStatus {
    CompactionStatus::Completed {
        counts: CompactionCounts {
            previous_messages: 4,
            current_messages: 2,
            previous_tokens: 900,
            current_tokens: 100,
            cost_usd_micros: None,
        },
    }
}

// Covers: a switch asks only while something was said since the session
// opened or its last completed handoff: a handoff that fails or is
// cancelled leaves the conversation to hand off, a plain compaction keeps
// it, and anything said after a handoff counts again.
// Owner: pure TUI handoff-need tracker
#[test]
fn a_switch_needs_a_handoff_once_something_was_said_since_the_last_one() {
    let cases: [(&str, Vec<SessionEvent>, bool); 7] = [
        ("nothing said", Vec::new(), false),
        ("a prompt without a reply", vec![prompt()], true),
        ("a reply", vec![prompt(), reply()], true),
        (
            "a completed handoff",
            vec![
                prompt(),
                reply(),
                handoff("c1"),
                compaction("c1", completed()),
            ],
            false,
        ),
        (
            "a failed handoff",
            vec![
                prompt(),
                reply(),
                handoff("c1"),
                compaction(
                    "c1",
                    CompactionStatus::Failed {
                        error: "rate limited".into(),
                    },
                ),
            ],
            true,
        ),
        (
            "a plain compaction",
            vec![prompt(), reply(), compaction("c2", completed())],
            true,
        ),
        (
            "a reply after a handoff",
            vec![
                prompt(),
                handoff("c1"),
                compaction("c1", completed()),
                reply(),
            ],
            true,
        ),
    ];
    for (case, events, expected) in cases {
        let mut need = HandoffNeed::default();
        for event in &events {
            need.observe(event);
        }
        assert_eq!(need.has_conversation(), expected, "{case}");
    }
}
