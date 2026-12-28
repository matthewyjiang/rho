use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{
    super::{open_spelled, sync_tests::test_index_record},
    write, SavedRow,
};

fn row(id: &str) -> SavedRow {
    let path = format!("/tmp/ws/{id}.jsonl");
    SavedRow {
        record: test_index_record(id, &path, "prompt"),
        stored_path: path.into(),
        workspace_key: "ws".into(),
    }
}

// Covers: a row whose triggers fail among saves written together must undo
// all it did, and leave the other rows and what their triggers wrote.
// Owner: session index
#[test]
fn a_failed_row_leaves_the_other_saves_written() {
    let root = TempDir::new().unwrap();
    let index = open_spelled(root.path()).unwrap();
    let saves = ["a", "refused", "b"].map(|id| index.saves.0.join(row(id)));
    index
        .db
        .lock()
        .unwrap()
        .execute_batch(
            "create temp trigger refused after insert on main.search_changes
             when new.path like '%refused%' begin select raise(abort, 'refused'); end",
        )
        .unwrap();

    index.saves.0.write_waiting(&index.db, write);

    let succeeded = saves.map(|save| save.result.try_recv().unwrap().is_ok());
    assert_eq!(succeeded, [true, false, true]);
    let written: (String, i64) = index
        .db
        .lock()
        .unwrap()
        .query_row(
            "select group_concat(id), (select count(*) from search_changes) from sessions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(written, ("a,b".to_owned(), 2));
}

// Covers: a save must wait only for the index it writes, and share the queue
// of every other save to that index.
// Owner: session index
#[test]
fn each_session_root_has_its_own_queue() {
    let (busy, other) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let writes = [busy.path(), busy.path(), other.path()].map(|root| {
        let index = open_spelled(root).unwrap();
        index.saves.0.join(row("a")).writes
    });
    assert_eq!(writes, [true, false, true]);
}
