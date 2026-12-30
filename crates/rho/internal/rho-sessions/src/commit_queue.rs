//! Writes that wait for one SQLite connection together share a commit, which
//! takes several file locks, each of which can be slow.
//!
//! Lock order: the connection, then the queue, which is held only to add to
//! it or empty it.

use std::{
    fmt,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
};

use rusqlite::{Connection, TransactionBehavior};

/// The rows of type `R` waiting to be written on one connection, each write
/// of which answers with a `T`. While there are any, the caller that brought
/// the first is on its way to write them all.
pub(crate) struct CommitQueue<R, T>(Mutex<Vec<Waiting<R, T>>>);

struct Waiting<R, T> {
    row: R,
    /// Dropped without a result when the write panics.
    done: Sender<anyhow::Result<T>>,
}

pub(crate) struct Joined<T> {
    /// Whether this caller has to write the queue.
    pub(crate) writes: bool,
    pub(crate) result: Receiver<anyhow::Result<T>>,
}

impl<R, T> CommitQueue<R, T> {
    /// Returns once `row` is committed, by this caller or an earlier one, or
    /// has failed. `write_row` must be the same for every row of the queue
    /// and run one statement: SQLite undoes a failed statement by itself, and
    /// the other rows of the transaction stand.
    pub(crate) fn write(
        &self,
        db: &Mutex<Connection>,
        row: R,
        write_row: impl Fn(&R, &Connection) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let joined = self.join(row);
        if joined.writes {
            self.write_waiting(db, write_row);
        }
        joined
            .result
            .recv()
            .unwrap_or_else(|_| anyhow::bail!("the database write panicked"))
    }

    pub(crate) fn join(&self, row: R) -> Joined<T> {
        let (done, result) = mpsc::channel();
        let mut queue = self.lock();
        queue.push(Waiting { row, done });
        Joined {
            writes: queue.len() == 1,
            result,
        }
    }

    pub(crate) fn write_waiting(
        &self,
        db: &Mutex<Connection>,
        write_row: impl Fn(&R, &Connection) -> anyhow::Result<T>,
    ) {
        // Nothing may panic or return until the queue is empty: a row left in
        // it would wait for ever, and so would each that joins it later.
        let mut connection = db.lock().unwrap_or_else(PoisonError::into_inner);
        let waiting = std::mem::take(&mut *self.lock());
        let results = write_all(&mut connection, &waiting, write_row).unwrap_or_else(|error| {
            let error = Arc::new(error);
            waiting
                .iter()
                .map(|_| Err(anyhow::Error::msg(Arc::clone(&error))))
                .collect()
        });
        // The first read after a commit moves SQLite's read mark, a write to a
        // mapped file that can wait for the disk. Done here, it holds up no
        // reader.
        let _ = connection.query_row("select 1 from sqlite_schema", [], |_| Ok(()));
        drop(connection);
        for (waiting, result) in waiting.into_iter().zip(results) {
            let _ = waiting.done.send(result);
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Waiting<R, T>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<R, T> Default for CommitQueue<R, T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<R, T> fmt::Debug for CommitQueue<R, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CommitQueue")
            .finish_non_exhaustive()
    }
}

/// Each row's result, in order. An error means that no row was written.
fn write_all<R, T>(
    connection: &mut Connection,
    waiting: &[Waiting<R, T>],
    write_row: impl Fn(&R, &Connection) -> anyhow::Result<T>,
) -> anyhow::Result<Vec<anyhow::Result<T>>> {
    // Left by a panic whose rollback failed.
    if !connection.is_autocommit() {
        connection.execute_batch("rollback")?;
    }
    if let [only] = waiting {
        return Ok(vec![write_row(&only.row, connection)]);
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut results = Vec::with_capacity(waiting.len());
    for waiting in waiting {
        match write_row(&waiting.row, &transaction) {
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
#[path = "commit_queue_tests.rs"]
mod tests;
