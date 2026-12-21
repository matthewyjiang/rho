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
    assert_eq!(
        serde_json::to_value(&history.messages).unwrap(),
        json!([{"role":"User","text":"visible"},{"role":"Assistant","text":"live reply"}])
    );
    let large = format!("Guest: {}", "é".repeat(MAX_TEXT / 2));
    history.pending = Some(large.clone());
    history.record(&user(&large));
    assert!(history.truncated);
    assert_eq!(history.messages.len(), 1);
    assert_eq!(history.messages[0].text.len(), MAX_TEXT - size_of::<Line>());
}
