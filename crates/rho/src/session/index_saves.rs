//! Writes the rows of session saves, those that wait together in one commit.

use std::{path::PathBuf, sync::Mutex};

use rusqlite::Connection;

use super::{upsert_record, SessionIndexRecord};
use crate::commit_queue::CommitQueue;

pub(super) struct SavedRow {
    /// As the index spells it (see [`super::RootSpelling`]).
    pub(super) stored_path: PathBuf,
    pub(super) workspace_key: String,
    pub(super) record: SessionIndexRecord,
}

/// The saves waiting to be written to one index.
#[derive(Default)]
pub(super) struct SaveQueue(CommitQueue<SavedRow, ()>);

impl SaveQueue {
    /// Returns once `row` is committed or has failed.
    pub(super) fn save(&self, db: &Mutex<Connection>, row: SavedRow) -> anyhow::Result<()> {
        self.0.write(db, row, write)
    }
}

fn write(row: &SavedRow, connection: &Connection) -> anyhow::Result<()> {
    upsert_record(
        connection,
        &row.stored_path,
        &row.workspace_key,
        &row.record,
    )
}

#[cfg(test)]
#[path = "index_saves_tests.rs"]
mod tests;
