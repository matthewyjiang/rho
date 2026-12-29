use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    thread,
};

use pretty_assertions::assert_eq;
use rusqlite::Connection;
use tempfile::TempDir;

use super::{CommitQueue, Joined};

type Row = (&'static str, u64);

struct Store {
    _root: TempDir,
    path: PathBuf,
    db: Mutex<Connection>,
    queue: CommitQueue<Row, ()>,
}

impl Store {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite3");
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "journal_mode", "WAL").unwrap();
        db.execute_batch("create table rows (id text primary key, value integer)")
            .unwrap();
        Self {
            _root: root,
            path,
            db: Mutex::new(db),
            queue: CommitQueue::default(),
        }
    }

    /// Has `rows` wait, the first of which has to write them.
    fn join<const N: usize>(&self, rows: [Row; N]) -> [Joined<()>; N] {
        let joined = rows.map(|row| self.queue.join(row));
        for (at, joined) in joined.iter().enumerate() {
            assert_eq!(joined.writes, at == 0);
        }
        joined
    }

    fn other_process(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }

    fn committed(&self) -> Vec<(String, u64)> {
        let other_process = self.other_process();
        let mut rows = other_process
            .prepare("select id, value from rows order by id")
            .unwrap();
        let rows = rows
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    /// Runs `action` within each statement that inserts the row of `id`.
    fn on_insert_of(&self, id: &str, action: &str) {
        let db = self.db.lock().unwrap();
        db.execute_batch(&format!(
            "create temp trigger on_insert after insert on main.rows
             when new.id = '{id}' begin {action}; end"
        ))
        .unwrap();
    }
}

fn write((id, value): &Row, connection: &Connection) -> anyhow::Result<()> {
    connection.execute(
        "insert into rows values (?1, ?2) on conflict do update set value = excluded.value",
        (id, value),
    )?;
    Ok(())
}

fn succeeded(joined: &[Joined<()>]) -> Vec<bool> {
    joined
        .iter()
        .map(|joined| joined.result.try_recv().unwrap().is_ok())
        .collect()
}

// Covers: writes that waited together took a commit each, or one was told it
// was done before the commit; the later of two writes of a row must win.
// Owner: commit queue
#[test]
fn waiting_writes_share_one_commit_and_end_after_it() {
    let store = Store::new();
    let joined = store.join([("a", 1), ("b", 1), ("a", 2)]);
    let before_each_row = Mutex::new(Vec::new());

    store.queue.write_waiting(&store.db, |row, connection| {
        let ended = joined
            .iter()
            .filter(|write| write.result.try_recv().is_ok());
        let seen = (ended.count(), store.committed().len());
        before_each_row.lock().unwrap().push(seen);
        write(row, connection)
    });

    assert_eq!(before_each_row.into_inner().unwrap(), [(0, 0); 3]);
    assert_eq!(succeeded(&joined), [true, true, true]);
    assert_eq!(
        store.committed(),
        [("a".to_owned(), 2), ("b".to_owned(), 1)]
    );
}

// Covers: a row that fails among others must fail its own write, which waits
// on another thread, and leave the others written.
// Owner: commit queue
#[test]
fn a_failed_row_fails_only_its_own_write() {
    let store = Store::new();
    let joined = store.join([("a", 1)]);
    store.on_insert_of("refused", "select raise(abort, 'refused')");
    let failed = thread::scope(|scope| {
        let failing = scope.spawn(|| store.queue.write(&store.db, ("refused", 1), write));
        while store.queue.len() < 2 {
            thread::yield_now();
        }
        let last = store.queue.join(("b", 1));
        store.queue.write_waiting(&store.db, write);
        last.result.try_recv().unwrap().unwrap();
        failing.join().unwrap()
    });

    assert!(failed.is_err());
    assert_eq!(succeeded(&joined), [true]);
    assert_eq!(
        store.committed(),
        [("a".to_owned(), 1), ("b".to_owned(), 1)]
    );
}

// Covers: when SQLite ends the transaction at a row, as on a full disk, or
// refuses the commit, no write of the batch may pass for written, and no row
// may be committed on its own.
// Owner: commit queue
#[test]
fn a_lost_transaction_fails_every_write_in_it() {
    for lost_by in [
        "select raise(rollback, 'lost')",
        // Checked at the commit, which it fails.
        "insert into child values ('no such parent')",
    ] {
        let store = Store::new();
        let joined = store.join([("a", 1), ("lost", 1), ("b", 1)]);
        store
            .db
            .lock()
            .unwrap()
            .execute_batch(
                "pragma foreign_keys = on;
                 create table parent (id text primary key);
                 create table child (id references parent deferrable initially deferred);",
            )
            .unwrap();
        store.on_insert_of("lost", lost_by);

        store.queue.write_waiting(&store.db, write);

        assert_eq!(succeeded(&joined), [false, false, false], "{lost_by}");
        assert_eq!(store.committed(), [], "{lost_by}");
    }
}

// Covers: while another process holds the write lock, each write of a batch
// waited out the busy timeout after the one before it.
// Owner: commit queue
#[test]
fn a_batch_waits_for_another_writer_once() {
    static WAITS: AtomicUsize = AtomicUsize::new(0);
    let store = Store::new();
    let joined = store.join([("a", 1), ("b", 1), ("c", 1)]);
    let give_up = |_| {
        WAITS.fetch_add(1, Ordering::Relaxed);
        false
    };
    store
        .db
        .lock()
        .unwrap()
        .busy_handler(Some(give_up))
        .unwrap();
    let other_process = store.other_process();
    other_process.execute_batch("begin immediate").unwrap();

    store.queue.write_waiting(&store.db, write);

    assert_eq!(WAITS.load(Ordering::Relaxed), 1);
    assert_eq!(succeeded(&joined), [false, false, false]);
    other_process.execute_batch("rollback").unwrap();
    store.queue.write(&store.db, ("later", 1), write).unwrap();
    assert_eq!(store.committed(), [("later".to_owned(), 1)]);
}

// Covers: a panic in a batch must end the writes waiting on it, commit nothing,
// and leave neither a transaction nor a write that keeps later ones waiting.
// Owner: commit queue
#[test]
fn a_panic_in_a_batch_ends_its_writes_and_later_ones_work() {
    let store = Store::new();
    let joined = store.join([("a", 1), ("b", 1)]);
    let written = &AtomicUsize::new(0);
    let panicked = thread::scope(|scope| {
        let write_row = move |row: &Row, connection: &Connection| {
            write(row, connection)?;
            assert_eq!(written.fetch_add(1, Ordering::Relaxed), 0, "injected");
            Ok(())
        };
        let writer = scope.spawn({
            let store = &store;
            move || store.queue.write_waiting(&store.db, write_row)
        });
        writer.join().is_err()
    });

    assert!(panicked);
    for write in &joined {
        assert!(write.result.recv().is_err());
    }
    store.queue.write(&store.db, ("later", 1), write).unwrap();
    assert_eq!(store.committed(), [("later".to_owned(), 1)]);
}

// Covers: a panic of another user of the connection, with its transaction
// left open, while writes wait for it must not strand them or fail them.
// Owner: commit queue
#[test]
fn writes_go_on_after_a_panic_on_the_connection_they_wait_for() {
    let store = Store::new();
    let joined = store.join([("a", 1), ("b", 1)]);
    let panicked = thread::scope(|scope| {
        let user = scope.spawn(|| {
            let connection = store.db.lock().unwrap();
            connection.execute_batch("begin immediate").unwrap();
            panic!("injected");
        });
        user.join().is_err()
    });

    assert!(panicked);
    store.queue.write_waiting(&store.db, write);

    assert_eq!(succeeded(&joined), [true, true]);
    store.queue.write(&store.db, ("later", 1), write).unwrap();
    assert_eq!(
        store.committed(),
        [("a", 1), ("b", 1), ("later", 1)].map(|(id, count)| (id.to_owned(), count))
    );
}

// Covers: once a write returned, a reader finds a read mark at the end of the
// log, so it writes none itself and can't wait for the disk to do that.
// Owner: commit queue (what it leaves readers to do).
#[cfg(unix)]
#[test]
fn a_write_leaves_readers_no_mark_to_move() {
    let store = Store::new();
    // SQLite's index of its log has the last frame at 16 and five marks at 100.
    let last_and_marks = || {
        let index = std::fs::read(store.path.with_extension("sqlite3-shm")).unwrap();
        let number = |at: usize| u32::from_ne_bytes(index[at..at + 4].try_into().unwrap());
        (number(16), [100, 104, 108, 112, 116].map(number))
    };

    store.queue.write(&store.db, ("a", 1), write).unwrap();
    let (last_of_one, marks_of_one) = last_and_marks();
    let _joined = store.join([("a", 2), ("b", 1)]);
    store.queue.write_waiting(&store.db, write);
    let (last_of_two, marks_of_two) = last_and_marks();

    assert!(last_of_one < last_of_two);
    assert!(marks_of_one.contains(&last_of_one), "{marks_of_one:?}");
    assert!(marks_of_two.contains(&last_of_two), "{marks_of_two:?}");
}
