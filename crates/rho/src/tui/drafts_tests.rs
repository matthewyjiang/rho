use pretty_assertions::assert_eq;

use super::*;

fn paste(start: usize, content: &str) -> DraftPaste {
    DraftPaste {
        start,
        marker_len: 3,
        content: content.into(),
    }
}

// Covers: queued messages come back above the message box as one text: each
// paste marker and the cursor still sit where they did in their message, and
// a `!` command below messages stays text instead of making them its command.
// Owner: composer drafts
#[test]
fn queued_messages_join_the_draft_above_the_message_box() {
    let queued = QueuedPrompt {
        prompt: "é body".into(),
        display_prompt: "é [1]".into(),
        paste_segments: vec![PasteSegment {
            start: 2,
            marker_len: 3,
            content: "body".into(),
        }],
        media: Vec::new(),
    };
    let message = Draft {
        message: DraftMessage {
            text: "ls [2]".into(),
            cursor: 2,
            pastes: vec![paste(3, "dir")],
            shell: Some(DraftShell::InContext),
        },
        attachments: Arc::default(),
    };

    assert_eq!(with_queued([], [], &message, &message), message);
    assert_eq!(
        with_queued([], [&queued], &message, &message).message,
        DraftMessage {
            text: "é [1]\n\n!ls [2]".into(),
            cursor: 10,
            pastes: vec![paste(2, "body"), paste(11, "dir")],
            shell: None,
        }
    );
}

// Covers: a draft that cannot be saved still comes back while the TUI runs,
// with what was added to it, and the person hears of it once.
// Owner: composer drafts
#[test]
fn an_unsavable_draft_lasts_until_quit() {
    let home = tempfile::tempdir().unwrap();
    // A directory where the file goes.
    let (writer, errors) = DraftWriter::spawn(Some(home.path().to_path_buf()));
    let owner = DraftOwner::session("one");
    let draft = Draft {
        message: typed("unsent", &[]),
        attachments: Arc::default(),
    };
    writer.save(owner.clone(), draft.clone());
    writer.save(DraftOwner::session("two"), draft.clone());

    writer.add(owner.clone(), draft.clone());

    assert_eq!(writer.take(&owner), Some(stacked(draft.clone(), draft)));
    assert!(!writer.flush());
    assert!(errors.try_recv().is_ok());
    assert!(errors.try_recv().is_err());
}

// Covers: text typed for a session that was never on screen is its draft
// later, though nothing saved a draft before.
// Owner: composer drafts
#[test]
fn text_added_for_another_session_waits_there() {
    let home = tempfile::tempdir().unwrap();
    let (writer, _errors) = DraftWriter::spawn(Some(home.path().join("drafts.sqlite")));
    let owner = DraftOwner::session("one");
    let draft = unsent("typed", &[], &[]);

    writer.add(owner.clone(), draft.clone());

    assert_eq!(writer.take(&owner), Some(draft));
}

// Covers: a prompt that could not be sent, held while its session's MCP
// servers connected, replaces the draft that came back meanwhile.
// Owner: composer drafts
#[test]
fn a_prompt_that_comes_back_joins_what_the_message_box_holds() {
    let mut app = crate::tui::tests::test_app();
    let document = |name: &str| {
        ChatMedia::TextDocument(ChatTextDocument {
            name: name.into(),
            mime: "text/plain".into(),
            body: name.into(),
            truncated: false,
            warnings: Vec::new(),
        })
    };
    app.show_draft(unsent("typed", &[], &[document("a.txt")]));

    let turn = crate::tui::TurnPrompt::standard("sent".into(), "sent".into());
    app.give_back_turn(turn, vec![document("b.txt")], Vec::new());

    assert_eq!(app.input_ui.text(), "sent\n\ntyped");
    assert_eq!(
        app.input_ui.attachments(),
        ["a.txt", "b.txt"].map(|name| ComposerAttachment::Ready(document(name)))
    );
}
