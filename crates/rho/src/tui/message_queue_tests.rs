use pretty_assertions::assert_eq;
use rho_protocol::{ContentBlock, MessageOrigin, QueuedMessage};

use super::*;
use crate::tui::{pending_input::PendingInputAction, tests::test_app};

fn message(turn: &str, from: Option<MessageOrigin>) -> QueuedMessage {
    QueuedMessage::new(TurnId::new(turn), turn, /*attachments*/ 0, from)
}

fn queue(held: bool, turns: &[&str]) -> SessionQueue {
    let messages = turns.iter().map(|turn| message(turn, /*from*/ None));
    SessionQueue::new(held, messages.collect(), /*problem*/ None)
}

/// The message the edit key takes back.
fn edited(app: &mut App) -> Option<String> {
    app.recall_latest_pending_input();
    match app.pending.take_input_action() {
        Some(PendingInputAction::EditQueued(turn)) => Some(turn.as_str().to_owned()),
        _ => None,
    }
}

// Covers: a message taken back loses an attachment, or has a document's
// text in the message box; one with a block the box cannot hold is taken
// out of the queue, and the block is gone.
// Owner: taking a queued message back
#[test]
fn a_message_taken_back_has_what_it_was_sent_with() {
    let media = vec![
        ChatMedia::Image(ImageContent {
            data: "aW1hZ2U=".into(),
            mime_type: "image/png".into(),
        }),
        ChatMedia::TextDocument(ChatTextDocument {
            name: "notes (1).txt".into(),
            mime: "text/plain".into(),
            body: "a\n<<<\nb\n>>>".into(),
            truncated: true,
            warnings: vec!["page 2 is empty".into()],
        }),
    ];
    let turn = TurnPrompt::standard("look\nat this".into(), "look at this".into());
    let mut content = prompt_content(&turn, &media);

    assert_eq!(
        draft_of(content.clone()),
        Some(drafts::unsent("look\nat this", &[], &media))
    );

    content.push(ContentBlock::ResourceLink {
        uri: "file:///notes".into(),
        name: "notes".into(),
        description: None,
    });
    assert_eq!(draft_of(content), None);
}

// Covers: the edit key takes the last of the messages that wait for the
// person, which would run ahead of the others once sent again, or another
// session's message instead of the person's own.
// Owner: which queued message the edit key takes
#[test]
fn the_edit_key_takes_the_message_to_go_on_with() {
    let mut app = test_app();
    app.show_queue(queue(/*held*/ true, &["first", "last"]));
    assert_eq!(edited(&mut app).as_deref(), Some("first"));

    let session =
        MessageOrigin::session(rho_protocol::SessionId::new("other"), /*title*/ None);
    let mut runs_on = queue(/*held*/ false, &["first", "last"]);
    runs_on.messages.push(message("theirs", Some(session)));
    app.show_queue(runs_on);
    assert_eq!(edited(&mut app).as_deref(), Some("last"));
}
