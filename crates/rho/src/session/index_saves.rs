//! Writes the rows of session saves. A commit takes several file locks, each
//! of which can be slow, so saves that arrive while the connection is busy
//! are written together and share one.
//!
//! Lock order: the connection, then the queue, which is held only to add to
//! it or empty it.

use std::{
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
};

use rusqlite::{Connection, TransactionBehavior};

use super::{upsert_record, SessionIndexRecord};

pub(super) struct SavedRow {
    /// As the index spells it (see [`super::RootSpelling`]).
    pub(super) stored_path: PathBuf,
    pub(super) workspace_key: String,
    pub(super) record: SessionIndexRecord,
}

impl SavedRow {
    /// One statement, so SQLite undoes a failed row by itself and the others
    /// of its transaction stand.
    fn write(&self, connection: &Connection) -> anyhow::Result<()> {
        upsert_record(
            connection,
            &self.stored_path,
            &self.workspace_key,
            &self.record,
        )
    }
}

/// The saves waiting to be written to one index. While there are any, the
/// first of them is on its way to write them all.
#[derive(Default)]
pub(super) struct SaveQueue(Mutex<Vec<QueuedSave>>);

struct QueuedSave {
    row: SavedRow,
    /// Dropped without a result when the write panics.
    done: Sender<anyhow::Result<()>>,
}

struct Joined {
    /// Whether this save has to write the queue.
    writes: bool,
    result: Receiver<anyhow::Result<()>>,
}

impl SaveQueue {
    /// Returns once `row` is committed, by this save or an earlier one, or
    /// has failed.
    pub(super) fn save(&self, db: &Mutex<Connection>, row: SavedRow) -> anyhow::Result<()> {
        let joined = self.join(row);
        if joined.writes {
            self.write_waiting(db, SavedRow::write);
        }
        joined
            .result
            .recv()
            .unwrap_or_else(|_| anyhow::bail!("the write of the session's index row panicked"))
    }

    fn join(&self, row: SavedRow) -> Joined {
        let (done, result) = mpsc::channel();
        let mut queue = self.lock();
        queue.push(QueuedSave { row, done });
        Joined {
            writes: queue.len() == 1,
            result,
        }
    }

    fn write_waiting(
        &self,
        db: &Mutex<Connection>,
        write_row: impl Fn(&SavedRow, &Connection) -> anyhow::Result<()>,
    ) {
        // Nothing may panic or return until the queue is empty: a save left in
        // it would wait for ever, and so would each that joins it later.
        let mut connection = db.lock().unwrap_or_else(PoisonError::into_inner);
        let saves = std::mem::take(&mut *self.lock());
        let results = write_all(&mut connection, &saves, write_row).unwrap_or_else(|error| {
            let error = Arc::new(error);
            saves
                .iter()
                .map(|_| Err(anyhow::Error::msg(Arc::clone(&error))))
                .collect()
        });
        drop(connection);
        for (save, result) in saves.into_iter().zip(results) {
            let _ = save.done.send(result);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<QueuedSave>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Each save's result, in order. An error means that no row was written.
fn write_all(
    connection: &mut Connection,
    saves: &[QueuedSave],
    write_row: impl Fn(&SavedRow, &Connection) -> anyhow::Result<()>,
) -> anyhow::Result<Vec<anyhow::Result<()>>> {
    // Left by a panic whose rollback failed.
    if !connection.is_autocommit() {
        connection.execute_batch("rollback")?;
    }
    if let [save] = saves {
        return Ok(vec![write_row(&save.row, connection)]);
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut results = Vec::with_capacity(saves.len());
    for save in saves {
        match write_row(&save.row, &transaction) {
            // Some failures, such as a full disk, end the transaction. A row
            // written after that would be committed on its own.
            Err(error) if transaction.is_autocommit() => return Err(error),
            result => results.push(result),
        }
    }
    transaction.commit()?;
    Ok(results)
}

#[cfg(test)]
#[path = "index_saves_tests.rs"]
mod tests;
