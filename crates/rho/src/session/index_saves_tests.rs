use std::{
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    thread,
};

use pretty_assertions::assert_eq;
use rusqlite::Connection;
use tempfile::TempDir;

use super::{
    super::{open_spelled, sync_tests::test_index_record, OpenIndex},
    Joined, SavedRow,
};

fn row(id: &str, message_count: u64) -> SavedRow {
    let path = format!("/tmp/ws/{id}.jsonl");
    let mut record = test_index_record(id, &path, "prompt");
    record.summary.message_count = message_count;
    SavedRow {
        stored_path: path.into(),
        workspace_key: "ws".into(),
        record,
    }
}

/// An index with `rows` waiting, the first of whose saves has to write them.
fn index_with_waiting<const N: usize>(
    root: &TempDir,
    rows: [SavedRow; N],
) -> (OpenIndex, [Joined; N]) {
    let index = open_spelled(root.path()).unwrap();
    let joined = rows.map(|row| index.saves.join(row));
    for (at, joined) in joined.iter().enumerate() {
        assert_eq!(joined.writes, at == 0);
    }
    (index, joined)
}

/// The ids and message counts another process sees.
fn committed(root: &Path) -> Vec<(String, u64)> {
    let other_process = Connection::open(root.join("index.sqlite3")).unwrap();
    let mut rows = other_process
        .prepare("select id, message_count from sessions order by id")
        .unwrap();
    let rows = rows
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

/// Runs `action` within each statement that inserts the row of `id`.
fn on_insert_of(index: &OpenIndex, id: &str, action: &str) {
    let connection = index.db.lock().unwrap();
    connection
        .execute_batch(&format!(
            "create temp trigger on_insert after insert on main.sessions
             when new.id = '{id}' begin {action}; end"
        ))
        .unwrap();
}

fn succeeded(joined: &[Joined]) -> Vec<bool> {
    joined
        .iter()
        .map(|joined| joined.result.try_recv().unwrap().is_ok())
        .collect()
}

// Covers: saves that waited together took a commit each, or one was told it
// was done before the commit; the later of two saves of a session must win.
// Owner: session index
#[test]
fn waiting_saves_share_one_commit_and_end_after_it() {
    let root = TempDir::new().unwrap();
    let (index, joined) = index_with_waiting(&root, [row("a", 1), row("b", 1), row("a", 2)]);
    let before_each_row = Mutex::new(Vec::new());

    index.saves.write_waiting(&index.db, |row, connection| {
        let ended = joined.iter().filter(|save| save.result.try_recv().is_ok());
        let seen = (ended.count(), committed(root.path()).len());
        before_each_row.lock().unwrap().push(seen);
        row.write(connection)
    });

    assert_eq!(before_each_row.into_inner().unwrap(), [(0, 0); 3]);
    assert_eq!(succeeded(&joined), [true, true, true]);
    assert_eq!(
        committed(root.path()),
        [("a".to_owned(), 2), ("b".to_owned(), 1)]
    );
}

// Covers: a row that fails among others must fail its own save, which waits
// on another thread, and leave the others written.
// Owner: session index
#[test]
fn a_failed_row_fails_only_its_own_save() {
    let root = TempDir::new().unwrap();
    let (index, joined) = index_with_waiting(&root, [row("a", 1)]);
    on_insert_of(&index, "refused", "select raise(abort, 'refused')");
    let failed = thread::scope(|scope| {
        let failing = scope.spawn(|| index.saves.save(&index.db, row("refused", 1)));
        while index.saves.lock().len() < 2 {
            thread::yield_now();
        }
        let last = index.saves.join(row("b", 1));
        index.saves.write_waiting(&index.db, SavedRow::write);
        last.result.try_recv().unwrap().unwrap();
        failing.join().unwrap()
    });

    assert!(failed.is_err());
    assert_eq!(succeeded(&joined), [true]);
    assert_eq!(
        committed(root.path()),
        [("a".to_owned(), 1), ("b".to_owned(), 1)]
    );
}

// Covers: when SQLite ends the transaction at a row, as on a full disk, or
// refuses the commit, no save of the batch may pass for written, and no row
// may be committed on its own.
// Owner: session index
#[test]
fn a_lost_transaction_fails_every_save_in_it() {
    for lost_by in [
        "select raise(rollback, 'lost')",
        // Checked at the commit, which it fails.
        "insert into child values ('no such parent')",
    ] {
        let root = TempDir::new().unwrap();
        let (index, joined) = index_with_waiting(&root, [row("a", 1), row("lost", 1), row("b", 1)]);
        index
            .db
            .lock()
            .unwrap()
            .execute_batch(
                "pragma foreign_keys = on;
                 create table parent (id text primary key);
                 create table child (id references parent deferrable initially deferred);",
            )
            .unwrap();
        on_insert_of(&index, "lost", lost_by);

        index.saves.write_waiting(&index.db, SavedRow::write);

        assert_eq!(succeeded(&joined), [false, false, false], "{lost_by}");
        assert_eq!(committed(root.path()), [], "{lost_by}");
    }
}

// Covers: while another process holds the write lock, each save of a batch
// waited out the busy timeout after the one before it.
// Owner: session index
#[test]
fn a_batch_waits_for_another_writer_once() {
    static WAITS: AtomicUsize = AtomicUsize::new(0);
    let root = TempDir::new().unwrap();
    let (index, joined) = index_with_waiting(&root, [row("a", 1), row("b", 1), row("c", 1)]);
    let give_up = |_| {
        WAITS.fetch_add(1, Ordering::Relaxed);
        false
    };
    index
        .db
        .lock()
        .unwrap()
        .busy_handler(Some(give_up))
        .unwrap();
    let other_process = Connection::open(root.path().join("index.sqlite3")).unwrap();
    other_process.execute_batch("begin immediate").unwrap();

    index.saves.write_waiting(&index.db, SavedRow::write);

    assert_eq!(WAITS.load(Ordering::Relaxed), 1);
    assert_eq!(succeeded(&joined), [false, false, false]);
    other_process.execute_batch("rollback").unwrap();
    index.saves.save(&index.db, row("later", 1)).unwrap();
    assert_eq!(committed(root.path()), [("later".to_owned(), 1)]);
}

// Covers: a panic in a batch must end the saves waiting on it, commit nothing,
// and leave neither a transaction nor a save that keeps later ones waiting.
// Owner: session index
#[test]
fn a_panic_in_a_batch_ends_its_saves_and_later_ones_work() {
    let root = TempDir::new().unwrap();
    let (index, joined) = index_with_waiting(&root, [row("a", 1), row("b", 1)]);
    let written = &AtomicUsize::new(0);
    let panicked = thread::scope(|scope| {
        let write_row = move |row: &SavedRow, connection: &Connection| {
            row.write(connection)?;
            assert_eq!(written.fetch_add(1, Ordering::Relaxed), 0, "injected");
            Ok(())
        };
        let writer = scope.spawn({
            let index = &index;
            move || index.saves.write_waiting(&index.db, write_row)
        });
        writer.join().is_err()
    });

    assert!(panicked);
    for save in &joined {
        assert!(save.result.recv().is_err());
    }
    index.saves.save(&index.db, row("later", 1)).unwrap();
    assert_eq!(committed(root.path()), [("later".to_owned(), 1)]);
}

// Covers: a panic of another user of the connection, with its transaction
// left open, while saves wait for it must not strand them or fail them.
// Owner: session index
#[test]
fn saves_go_on_after_a_panic_on_the_connection_they_wait_for() {
    let root = TempDir::new().unwrap();
    let (index, joined) = index_with_waiting(&root, [row("a", 1), row("b", 1)]);
    let panicked = thread::scope(|scope| {
        let user = scope.spawn(|| {
            let connection = index.db.lock().unwrap();
            connection.execute_batch("begin immediate").unwrap();
            panic!("injected");
        });
        user.join().is_err()
    });

    assert!(panicked);
    index.saves.write_waiting(&index.db, SavedRow::write);

    assert_eq!(succeeded(&joined), [true, true]);
    index.saves.save(&index.db, row("later", 1)).unwrap();
    assert_eq!(
        committed(root.path()),
        [("a", 1), ("b", 1), ("later", 1)].map(|(id, count)| (id.to_owned(), count))
    );
}

// Covers: a save must wait only for the index it writes, and share the queue
// of every other save to that index.
// Owner: session index
#[test]
fn each_session_root_has_its_own_queue() {
    let (busy, other) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let writes = [busy.path(), busy.path(), other.path()].map(|root| {
        let index = open_spelled(root).unwrap();
        index.saves.join(row("a", 1)).writes
    });
    assert_eq!(writes, [true, false, true]);
}
