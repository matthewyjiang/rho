//! Whether a walk over every saved session ever ended for an index, kept in
//! it: a daemon that starts then need not wait for its own first walk before
//! it lists what the index has.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension};

use super::schema::INDEX_SCHEMA_VERSION;

/// Says so for the index at `stored_root`, as rows spell it. Only a walk that
/// has compared every file may: a save knows of one session.
///
/// Not part of the schema, so an index without the table is one no walk has
/// ended for, and an older Rho neither sees nor needs it. A migration that
/// makes rows stale raises the version, and a home moved elsewhere has
/// another root, so neither passes for walked.
pub(super) fn record(connection: &Connection, stored_root: &Path) -> rusqlite::Result<()> {
    connection.execute_batch(
        "create table if not exists whole_walks (
             root text primary key,
             schema_version integer not null
         )",
    )?;
    connection.execute(
        "insert or replace into whole_walks (root, schema_version) values (?1, ?2)",
        (stored_root.to_string_lossy(), INDEX_SCHEMA_VERSION),
    )?;
    Ok(())
}

/// Whether [`record`] was called for this index as it is now.
pub(super) fn is_recorded(connection: &Connection, stored_root: &Path) -> rusqlite::Result<bool> {
    let has_table: bool = connection.query_row(
        "select exists(select 1 from sqlite_schema where name = 'whole_walks')",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(false);
    }
    let version: Option<u32> = connection
        .query_row(
            "select schema_version from whole_walks where root = ?1",
            [stored_root.to_string_lossy()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(version == Some(INDEX_SCHEMA_VERSION))
}
