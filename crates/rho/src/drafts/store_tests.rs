use pretty_assertions::assert_eq;
use rusqlite::Connection;

use super::*;

fn image(data: &str) -> DraftAttachment {
    DraftAttachment::Image(ImageContent {
        data: data.into(),
        mime_type: "image/png".into(),
    })
}

fn message(text: &str) -> DraftMessage {
    DraftMessage {
        text: text.into(),
        cursor: 2,
        pastes: vec![DraftPaste {
            start: 0,
            marker_len: 1,
            content: "a\nb".into(),
        }],
        shell: Some(DraftShell::InContext),
        copies: DaemonCopies {
            taken: vec![TurnId::new("waits")],
            unanswered: vec![IdempotencyKey::new("sent")],
        },
    }
}

fn join(above: Draft, below: Draft) -> Draft {
    let text = format!("{}, {}", above.message.text, below.message.text);
    Draft {
        message: message(&text),
        attachments: Arc::new(
            [above, below]
                .iter()
                .flat_map(|draft| draft.attachments.to_vec())
                .collect(),
        ),
    }
}

// Covers: a draft reads back whole in another process, each owner's apart,
// and a keystroke, which writes no attachment again, leaves its own there,
// also when another rho saved the same owner's draft between.
// Owner: drafts store
#[test]
fn a_draft_reads_back_whole_and_keeps_its_attachments() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("tui-drafts.sqlite3");
    let session = DraftOwner::session("one");
    let folder = DraftOwner::folder(home.path());
    let attachments = vec![
        image("aGk="),
        DraftAttachment::Document {
            name: "notes.pdf".into(),
            mime: "application/pdf".into(),
            body: "text".into(),
            truncated: true,
            warnings: vec!["page 2".into()],
        },
    ];
    let store = DraftStore::open(&path).unwrap();
    let save = |owner, text, revision, attachments: &[DraftAttachment]| {
        store
            .save(owner, &message(text), revision, attachments)
            .unwrap();
    };
    save(&session, "first", "a", &attachments);
    save(&session, "another rho's", "b", &[image("eW8=")]);
    save(&session, "second", "a", &attachments);
    save(&folder, "elsewhere", "c", &[]);

    let reopened = DraftStore::open_existing(&path).unwrap().unwrap();
    assert_eq!(
        reopened.take(&session, join).unwrap(),
        Some(Draft {
            message: message("second"),
            attachments: Arc::new(attachments),
        })
    );

    // Its attachments go with it, rather than join the next draft.
    reopened.remove([&session]).unwrap();
    save(&session, "third", "d", &[]);
    assert_eq!(
        [session, folder].map(|owner| store.take(&owner, join).unwrap()),
        ["third", "elsewhere"].map(|text| Some(Draft {
            message: message(text),
            attachments: Arc::default(),
        }))
    );
}

// Covers: what a session was left with outlasts what another rho that still
// shows the session types and clears there, and comes back once, oldest first
// and above that rho's text.
// Owner: drafts store
#[test]
fn a_left_draft_is_not_written_over() {
    let home = tempfile::tempdir().unwrap();
    let store = DraftStore::open(home.path().join("tui-drafts.sqlite3")).unwrap();
    let owner = DraftOwner::session("one");
    let draft = |text, data| Draft {
        message: message(text),
        attachments: Arc::new(vec![image(data)]),
    };
    store.leave(&owner, &draft("queued", "aGk=")).unwrap();
    store.clear(&owner).unwrap();
    // On screen as it is left, and left by a second rho that showed it.
    let typed = draft("typed", "eW8=");
    store
        .save(&owner, &typed.message, "a", &typed.attachments)
        .unwrap();
    store.leave(&owner, &typed).unwrap();
    store.leave(&owner, &typed).unwrap();
    let shown = message("another rho's");
    store.save(&owner, &shown, "b", &[]).unwrap();

    let whole = Draft {
        message: message("queued, typed, another rho's"),
        attachments: Arc::new(vec![image("aGk="), image("eW8=")]),
    };
    assert_eq!(store.take(&owner, join).unwrap(), Some(whole.clone()));
    assert_eq!(store.take(&owner, join).unwrap(), Some(whole));
}

// Covers: a draft that does not read, on screen or left, hides no other of its
// owner, now or later, and stays in the file.
// Owner: drafts store
#[test]
fn a_draft_that_does_not_read_is_skipped_and_kept() {
    let draft = |text: &str| Draft {
        message: message(text),
        attachments: Arc::default(),
    };
    for (damaged, readable) in [(0, "one, two"), (1, "two, shown"), (2, "one, shown")] {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("tui-drafts.sqlite3");
        let store = DraftStore::open(&path).unwrap();
        let owner = DraftOwner::session("one");
        store.leave(&owner, &draft("one")).unwrap();
        store.leave(&owner, &draft("two")).unwrap();
        store.save(&owner, &message("shown"), "a", &[]).unwrap();
        let file = Connection::open(&path).unwrap();
        file.execute("UPDATE drafts SET message = '{' WHERE slot = ?1", [damaged])
            .unwrap();

        assert_eq!(store.take(&owner, join).unwrap(), Some(draft(readable)));
        store.save(&owner, &message("typed"), "b", &[]).unwrap();
        store.leave(&owner, &draft("left")).unwrap();
        assert_eq!(
            store.take(&owner, join).unwrap(),
            Some(draft("left, typed"))
        );

        let kept: i64 = file
            .query_row(
                "SELECT COUNT(*) FROM drafts WHERE message = '{'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kept, 1, "slot {damaged}");
    }
}

// Covers: a file a newer rho wrote is refused and left as it is.
// Owner: drafts store
#[test]
fn a_newer_file_is_left_alone() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("tui-drafts.sqlite3");
    drop(DraftStore::open(&path).unwrap());
    let newer = migrations::SCHEMA_VERSION + 1;
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", newer)
        .unwrap();

    let error = DraftStore::open(&path).unwrap_err();
    assert!(
        matches!(error, DraftError::UnsupportedSchema { found, .. } if found == newer),
        "{error}"
    );
    let version: i64 = Connection::open(&path)
        .unwrap()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, newer);
}
