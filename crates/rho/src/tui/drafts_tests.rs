use pretty_assertions::assert_eq;

use super::*;
use crate::{
    drafts::{DraftStore, Fingerprint},
    tui::composer_buffer::ComposerEditKey,
};

fn paste(start: usize, content: &str) -> DraftPaste {
    DraftPaste {
        start,
        marker_len: 3,
        content: content.into(),
    }
}

// Covers: steers come back above the message box as one text: each
// paste marker and the cursor still sit where they did in their message, and
// a `!` command below messages stays text instead of making them its command.
// Owner: composer drafts
#[test]
fn unread_steers_join_the_draft_above_the_message_box() {
    let steer = QueuedPrompt {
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
            copies: Default::default(),
        },
        attachments: Arc::default(),
    };

    assert_eq!(with_unsent([], [], &message, &message), message);
    assert_eq!(
        with_unsent([], [&steer], &message, &message).message,
        DraftMessage {
            text: "é [1]\n\n!ls [2]".into(),
            cursor: 10,
            pastes: vec![paste(2, "body"), paste(11, "dir")],
            shell: None,
            copies: Default::default(),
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

    let added = unsent("added", &[], &[]);
    writer.add(owner.clone(), added.clone());

    assert_eq!(writer.take(&owner), Some(stacked(added, draft)));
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

// Covers: text the drafts file could not take at first is saved once it can
// be, in order, and writes over neither the draft on screen there nor other
// such text; also when the session was opened meanwhile, though its draft
// could not be read.
// Owner: composer drafts
#[test]
fn text_kept_while_the_file_fails_joins_the_draft_there() {
    for opened_meanwhile in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("drafts");
        let file = folder.join("drafts.sqlite");
        let owner = DraftOwner::session("one");
        let [shown, first, second] =
            ["shown", "first", "second"].map(|text| unsent(text, &[], &[]));
        std::fs::create_dir(&folder).unwrap();
        DraftStore::open(&file)
            .unwrap()
            .save(&owner, &shown.message, "a", &shown.attachments)
            .unwrap();
        // The file cannot be reached for a while.
        let aside = home.path().join("aside");
        std::fs::rename(&folder, &aside).unwrap();
        std::fs::write(&folder, "").unwrap();

        let (writer, _errors) = DraftWriter::spawn(Some(file));
        writer.add(owner.clone(), first.clone());
        writer.add(owner.clone(), second.clone());
        let added = stacked(first, second);
        if opened_meanwhile {
            assert_eq!(writer.take(&owner), Some(added.clone()));
        }
        assert!(!writer.flush());
        std::fs::remove_file(&folder).unwrap();
        std::fs::rename(&aside, &folder).unwrap();
        assert!(writer.flush());

        let whole = if opened_meanwhile {
            // `added` is on screen now, and the one it hid was left.
            stacked(shown, added)
        } else {
            stacked(added, shown)
        };
        assert_eq!(writer.take(&owner), Some(whole), "{opened_meanwhile}");
    }
}

// Covers: text that came back from memory while the file failed, and was then
// sent, does not come back again from the file.
// Owner: composer drafts
#[test]
fn text_sent_after_the_file_failed_stays_gone() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("drafts");
    let file = folder.join("drafts.sqlite");
    let owner = DraftOwner::folder(home.path());
    let typed = unsent("typed", &[], &[]);
    std::fs::create_dir(&folder).unwrap();
    // On screen last, and not left, as when the file fails in between.
    DraftStore::open(&file)
        .unwrap()
        .save(&owner, &typed.message, "a", &typed.attachments)
        .unwrap();
    let aside = home.path().join("aside");
    std::fs::rename(&folder, &aside).unwrap();
    std::fs::write(&folder, "").unwrap();
    let (writer, _errors) = DraftWriter::spawn(Some(file));
    writer.leave(owner.clone(), typed.clone());
    assert_eq!(writer.take(&owner), Some(typed));
    std::fs::remove_file(&folder).unwrap();
    std::fs::rename(&aside, &folder).unwrap();

    writer.save(owner.clone(), Draft::default());

    assert_eq!(writer.take(&owner), None);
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

// Covers: what was entered on a surface comes back while the TUI runs when no
// file can take it, as with `--no-save`, and from the file once it can; a
// place sent since stays empty.
// Owner: composer drafts
#[test]
fn surface_input_waits_for_a_file_that_can_take_it() {
    let place = |path: &str| InputPlace {
        surface: "board".into(),
        path: path.parse().unwrap(),
    };
    let entered = SurfaceInput {
        value: "file".into(),
        replaced: Fingerprint::of(&serde_json::Value::Null),
    };
    let owner = DraftOwner::session("one");
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("drafts");
    let file = folder.join("drafts.sqlite");
    // A file where the folder goes.
    std::fs::write(&folder, "").unwrap();
    for path in [None, Some(file.clone())] {
        let (writer, _errors) = DraftWriter::spawn(path.clone());
        writer.enter(
            owner.clone(),
            [
                (place("/a"), Some(entered.clone())),
                (place("/b"), Some(entered.clone())),
            ]
            .into(),
        );
        writer.enter(owner.clone(), [(place("/a"), None)].into());
        let kept = BTreeMap::from([(place("/b"), entered.clone())]);
        assert_eq!(writer.entered(owner.clone()), kept, "{path:?}");
        if path.is_some() {
            std::fs::remove_file(&folder).unwrap();
            writer.flush();
            assert_eq!(
                DraftStore::open(&file).unwrap().inputs(&owner).unwrap(),
                kept
            );
        }
    }
}

// Covers: with history recalled over a message the daemon may have too,
// sending the recalled one takes that message out of the queue, and its text
// is gone; or it runs twice once its text is back, or once Up put the same
// text from history in its place.
// Owner: composer drafts
#[test]
fn a_message_keeps_its_copies_while_history_is_recalled_over_it() {
    let copies = DaemonCopies {
        taken: vec![rho_protocol::TurnId::new("waits")],
        unanswered: vec![rho_protocol::IdempotencyKey::new("sent")],
    };
    let mut app = crate::tui::tests::test_app();
    for sent in ["earlier", "typed"] {
        app.input_ui.push_history_if_new(sent);
    }
    let mut draft = unsent("typed", &[], &[]);
    draft.message.copies = copies.clone();
    app.show_draft(draft);

    app.apply_input_edit_key(ComposerEditKey::Up);
    assert_eq!(
        (app.input_ui.text(), &app.drafts.copies),
        ("earlier", &DaemonCopies::default())
    );
    // A crash now finds them with the text.
    let saved = app.message_box().message;
    assert_eq!((saved.text.as_str(), &saved.copies), ("typed", &copies));

    // Back with Down, or by picking the same text in the history's search.
    for back in [
        |app: &mut App| app.apply_input_edit_key(ComposerEditKey::Down),
        |app: &mut App| app.recall_history_entry(1),
    ] {
        back(&mut app);
        assert_eq!(
            (app.input_ui.text(), &app.drafts.copies),
            ("typed", &copies)
        );
        app.apply_input_edit_key(ComposerEditKey::Up);
        assert_eq!(app.input_ui.text(), "earlier");
    }
}
