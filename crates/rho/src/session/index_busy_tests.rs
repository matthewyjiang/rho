use std::{fs, path::Path, sync::mpsc, time::Duration};

use pretty_assertions::assert_eq;
use rusqlite::{params, Connection};
use tempfile::TempDir;

use super::super::{
    persistence::{session_dir_in_root, test_transcript},
    SessionSummary,
};
use super::{
    list::read_with_behind,
    list_all_sessions, list_all_when, list_workspace_sessions, open_index, open_spelled,
    read_messages,
    reconcile::{finish_later_write, reconcile_to_list, ReconcileScope, WhenBusy},
    FileCheck, Messages,
};

/// A failure bound for a list, which must not wait at all.
const TRIPWIRE: Duration = Duration::from_secs(60);

/// Saves session `id` with `prompts`, as another program would: no row.
fn write_session(root: &Path, cwd: &Path, id: &str, created_at: u64, prompts: &[&str]) {
    let dir = session_dir_in_root(root, cwd);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{created_at}_{id}.jsonl")),
        test_transcript(cwd, id, created_at, prompts),
    )
    .unwrap();
}

/// The `(id, last prompt)` of every row, as the index holds it.
fn rows(root: &Path) -> Vec<(String, String)> {
    let index = open_index(root).unwrap();
    let connection = index.lock().unwrap();
    let mut statement = connection
        .prepare("select id, last_user_message from sessions order by id")
        .unwrap();
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    rows.map(Result::unwrap).collect()
}

fn owned(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    let row = |&(id, prompt): &(&str, &str)| (id.to_owned(), prompt.to_owned());
    rows.iter().map(row).collect()
}

/// Who has the index's write lock while a list runs.
#[derive(Clone, Copy, Debug)]
enum Holder {
    /// A save of this process.
    Save,
    /// Another process, for as long as a `VACUUM` takes.
    OtherProcess,
}

#[derive(Clone, Copy, Debug)]
enum List {
    Everywhere,
    Workspace,
}

impl List {
    fn run(self, root: &Path, cwd: &Path) -> Vec<SessionSummary> {
        match self {
            Self::Everywhere => list_all_sessions(root).unwrap(),
            Self::Workspace => list_workspace_sessions(root, cwd).unwrap(),
        }
    }
}

// Covers: a list that found a row behind its transcript waited for every save
// queued before it, or failed after five seconds of another process's lock. It
// must answer at once with what a list that writes would show, and the rows
// must still get written.
// Owner: session index reconciliation
#[test]
fn a_list_answers_in_full_while_the_index_is_being_written() {
    for holder in [Holder::Save, Holder::OtherProcess] {
        for list in [List::Everywhere, List::Workspace] {
            let root = TempDir::new().unwrap();
            let cwd = TempDir::new().unwrap();
            for (id, created_at) in [("kept", 10), ("changed", 20), ("gone", 30)] {
                write_session(root.path(), cwd.path(), id, created_at, &["old"]);
            }
            list_all_sessions(root.path()).unwrap();
            let index = open_index(root.path()).unwrap();
            index
                .lock()
                .unwrap()
                .execute(
                    "update sessions set title = 'by a person',
                        mark = '{\"kind\":\"pinned\",\"at\":7}' where id = 'changed'",
                    [],
                )
                .unwrap();
            write_session(root.path(), cwd.path(), "changed", 20, &["old", "newer"]);
            write_session(root.path(), cwd.path(), "unknown", 40, &["first"]);
            fs::remove_file(session_dir_in_root(root.path(), cwd.path()).join("30_gone.jsonl"))
                .unwrap();

            let other = Connection::open(root.path().join("index.sqlite3")).unwrap();
            let saving = match holder {
                Holder::Save => Some(index.lock().unwrap()),
                Holder::OtherProcess => {
                    other.execute_batch("begin immediate").unwrap();
                    None
                }
            };
            let (answer, answered) = mpsc::channel();
            let (list_root, list_cwd) = (root.path().to_owned(), cwd.path().to_owned());
            std::thread::spawn(move || answer.send(list.run(&list_root, &list_cwd)));
            let meanwhile = answered.recv_timeout(TRIPWIRE);
            // Another process keeps its lock until the write left for later
            // gave up on it.
            drop(saving);
            finish_later_write(root.path());
            let left_behind = rows(root.path());
            drop(other);

            let meanwhile = meanwhile.unwrap();
            let shown: Vec<_> = meanwhile
                .iter()
                .map(|session| {
                    (
                        session.id.as_str(),
                        session.last_user_message.as_deref().unwrap(),
                        session.title.as_deref(),
                        session.mark.is_some(),
                    )
                })
                .collect();
            assert_eq!(
                shown,
                [
                    ("unknown", "first", None, false),
                    ("changed", "newer", Some("by a person"), true),
                    ("kept", "old", None, false),
                ],
                "{holder:?} {list:?}"
            );
            let written = owned(&[("changed", "newer"), ("kept", "old"), ("unknown", "first")]);
            let expected = match holder {
                Holder::Save => written.clone(),
                Holder::OtherProcess => {
                    owned(&[("changed", "old"), ("gone", "old"), ("kept", "old")])
                }
            };
            assert_eq!(left_behind, expected, "{holder:?} {list:?}");
            assert_eq!(list.run(root.path(), cwd.path()), meanwhile);
            assert_eq!(rows(root.path()), written, "{holder:?} {list:?}");
        }
    }
}

// Covers: a session can save between a list's read of its file and its read of
// the rows; the list must show that save, not go back to what it read before.
// Owner: session index list
#[test]
fn a_row_written_after_its_transcript_was_read_is_listed_as_it_is() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    write_session(root.path(), cwd.path(), "saving", 10, &["old"]);
    list_all_sessions(root.path()).unwrap();
    write_session(root.path(), cwd.path(), "saving", 10, &["old", "read"]);
    write_session(root.path(), cwd.path(), "new", 20, &["read"]);

    let index = open_spelled(root.path()).unwrap();
    let writer = index.db.lock().unwrap();
    let behind = reconcile_to_list(root.path(), ReconcileScope::All, WhenBusy::Answer).unwrap();
    writer
        .execute_batch(
            "insert into sessions (workspace_key, id, cwd, path, created_at, updated_at,
                 message_count)
             select workspace_key, 'new', cwd, replace(path, '10_saving', '20_new'), 20, 20, 1
             from sessions;
             update sessions set last_user_message = 'saved since', file_size = file_size + 1000;",
        )
        .unwrap();
    let summaries = read_with_behind(
        &index.reader.lock().unwrap(),
        &index.spelling,
        Messages::Whole,
        "where message_count > ?1",
        params![0],
        behind.as_deref(),
    )
    .unwrap();
    drop(writer);
    finish_later_write(root.path());

    let mut shown: Vec<_> = summaries
        .into_iter()
        .map(|session| (session.id, session.last_user_message.unwrap()))
        .collect();
    shown.sort();
    assert_eq!(
        shown,
        owned(&[("new", "saved since"), ("saving", "saved since")])
    );
}

// Covers: a page reads its messages after the list read the rows. A session
// whose transcript was ahead of its row keeps what the list read, even without
// a text in it, one that saved in between is shown as saved, and one deleted in
// between is not shown.
// Owner: session index list
#[test]
fn messages_read_after_the_list_fit_the_sessions_it_shows() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    for (id, created_at) in [("kept", 10), ("ahead", 20), ("saves", 30), ("gone", 40)] {
        write_session(root.path(), cwd.path(), id, created_at, &["old"]);
    }
    list_all_sessions(root.path()).unwrap();
    write_session(root.path(), cwd.path(), "ahead", 20, &["old", "newer"]);

    let index = open_index(root.path()).unwrap();
    let writer = index.lock().unwrap();
    let mut shown = list_all_when(
        root.path(),
        WhenBusy::Answer,
        Messages::LeftOut,
        FileCheck::Every,
    )
    .unwrap();
    writer
        .execute_batch(
            "update sessions set last_user_message = 'saved since', message_count = 9,
                 updated_at = updated_at + 5 where id = 'saves';
             delete from sessions where id = 'gone';",
        )
        .unwrap();
    fs::remove_file(session_dir_in_root(root.path(), cwd.path()).join("40_gone.jsonl")).unwrap();
    let without_messages: Vec<_> = shown
        .iter()
        .filter(|session| session.last_user_message.is_none())
        .map(|session| session.id.clone())
        .collect();
    // As the transcript of a session no one wrote text in is read.
    let mut without_text = shown
        .iter()
        .find(|session| session.id == "ahead")
        .cloned()
        .unwrap();
    without_text.first_user_message = None;
    without_text.last_user_message = None;
    let mut read_again = vec![without_text.clone()];
    read_messages(root.path(), &mut read_again, |session| session).unwrap();
    read_messages(root.path(), &mut shown, |session| session).unwrap();
    drop(writer);
    finish_later_write(root.path());

    assert_eq!(without_messages, ["gone", "saves", "kept"]);
    assert_eq!(read_again, vec![without_text]);
    let shown: Vec<_> = shown
        .into_iter()
        .map(|session| {
            let last = session.last_user_message.unwrap();
            (session.id, last, session.message_count == 9)
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("saves".to_owned(), "saved since".to_owned(), true),
            ("ahead".to_owned(), "newer".to_owned(), false),
            ("kept".to_owned(), "old".to_owned(), false),
        ]
    );
}

// Covers: a daemon opens the index once and runs for days, so one that could
// not make the listing index then must still get it.
// Owner: session index
#[test]
fn a_list_that_writes_rows_makes_a_missing_listing_index() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let is_there = || -> bool {
        let index = open_index(root.path()).unwrap();
        let connection = index.lock().unwrap();
        connection
            .query_row(
                "select exists(select 1 from sqlite_schema where name = 'sessions_listing_idx')",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    let index = open_index(root.path()).unwrap();
    let drop_it = "drop index sessions_listing_idx";
    index.lock().unwrap().execute_batch(drop_it).unwrap();
    write_session(root.path(), cwd.path(), "new", 10, &["prompt"]);

    let before = is_there();
    list_all_sessions(root.path()).unwrap();

    assert_eq!((before, is_there()), (false, true));
}
