use pretty_assertions::assert_eq;

use super::*;
use crate::tui::{daemon_prompt::prompt_content, TurnPrompt};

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
