use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

// Covers: ambiguous input and thoughts stay out, and a maximum prompt keeps its UTF-8 tail.
// Owner: bounded daemon guest history.
#[test]
fn guest_history_budgets_only_confirmed_text() {
    let mut history = History::default();
    let user = |text: &str| {
        FeedEvent::from(SessionEvent::UserMessage {
            message: MessageId::new("user"),
            content: vec![ContentBlock::Text {
                text: text.to_owned(),
            }],
            steer: None,
        })
    };
    history.pending = Some("ambiguous".into());
    history.observe(&SessionEvent::State {
        state: rho_protocol::JobState::Completed,
        turn: None,
    });
    history.record(&user("ambiguous"));
    history.pending = Some("original".into());
    history.record(&user("changed"));
    history.pending = Some("visible".into());
    history.record(&user("visible"));
    history.record(&FeedEvent::from(SessionEvent::ThoughtChunk {
        message: MessageId::new("agent"),
        text: "hidden".repeat(MAX_TEXT),
    }));
    for text in ["live ", "reply"] {
        history.record(&FeedEvent::from(SessionEvent::AgentMessageChunk {
            message: MessageId::new("agent"),
            text: text.into(),
        }));
    }
    let ended = |text: &str| SessionEvent::TurnEnded {
        turn: rho_protocol::TurnId::new("t"),
        outcome: rho_protocol::TurnOutcome::Answered {
            text: text.to_owned(),
            stop: rho_protocol::AnswerStop::EndTurn,
        },
    };
    history.observe(&ended("live reply"));
    history.observe(&ended("whole reply"));
    assert_eq!(
        serde_json::to_value(&history.messages).unwrap(),
        json!([{"role":"User","text":"visible"},{"role":"Assistant","text":"live reply"},{"role":"Assistant","text":"whole reply"}])
    );
    history.record(&FeedEvent::from(SessionEvent::AgentMessageChunk {
        message: MessageId::new("intermediate"),
        text: "x".repeat(MAX_TEXT + 1),
    }));
    history.observe(&SessionEvent::ProviderRequest);
    history.observe(&ended("final answer"));
    assert_eq!(history.messages.back().unwrap().text, "final answer");
    let large = format!("Guest: {}", "é".repeat(MAX_TEXT / 2));
    history.pending = Some(large.clone());
    history.record(&user(&large));
    assert!(history.truncated);
    assert_eq!(history.messages.len(), 1);
    assert_eq!(history.messages[0].text.len(), MAX_TEXT - size_of::<Line>());
}
