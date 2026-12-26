//! Merges the full-text index of [`search_index`](super::search_index) into
//! one segment, which clears the words of deleted rows from it.

use rusqlite::{params, Connection, Transaction, TransactionBehavior};

use crate::sqlite_support::is_lock_contention;

/// How many pages one step of [`merge_words`] writes. On an index of 4.1 GB
/// a step took 0.3 s at the most.
pub(super) const MERGE_PAGES: i64 = 500;

/// Merges the full-text index into one segment, which holds no word of a
/// deleted row, a step of `pages` at a time. Calls `between_steps` after
/// each, which others can write in, and ends when it fails; the next call
/// then goes on, also after a restart. An index of no more pages than a step
/// is written anew instead, which leaves no such word either.
///
/// Call [`end_merge`] once it is recorded that the merge is done: until then
/// the next call finds this one, with nothing left to do.
pub(super) fn merge_words(
    connection: &Connection,
    pages: i64,
    mut between_steps: impl FnMut() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if !merge_is_begun(connection)? && !begin_merge(connection, pages)? {
        return Ok(());
    }
    loop {
        between_steps()?;
        match merge_step(connection, pages) {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            // Goes on where it is: a new merge would write it all again.
            Err(error) if is_lock_contention(&error) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// Whether a merge began that [`end_merge`] did not end: from the one's
/// transaction to the other's, FTS5 merges nothing by itself.
pub(super) fn merge_is_begun(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row(
        "select exists(select 1 from evidence_fts_config where k='automerge' and v=0)",
        [],
        |row| row.get(0),
    )
}

/// Has FTS5 merge by itself again, as it does by default.
pub(super) fn end_merge(connection: &Connection) -> rusqlite::Result<()> {
    configure(connection, "automerge", AUTOMERGE)
}

/// Begins the merge of [`merge_words`]; whether it takes more steps, as it
/// doesn't when the index is small and written anew.
fn begin_merge(connection: &Connection, pages: i64) -> rusqlite::Result<bool> {
    let start = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    // From how many segments on a step merges a level. With the default of 4,
    // 2 or 3 that others wrote meanwhile hide the unfinished merge, and a step
    // finds nothing to do.
    configure(&start, "usermerge", 2)?;
    // Or others would go on with the merge as they write, many steps at once.
    configure(&start, "automerge", 0)?;
    // FTS5 marks a deleted word by writing it again. It drops the marks only
    // in a merge into the topmost level of segments. A merge of all goes to a
    // new topmost level if segments are on two levels; from one it goes to
    // the next, which may be below that. So move some up, and write new ones
    // below them.
    write_nothing(&start)?;
    merge_step(&start, /*pages*/ 1)?;
    // A small index can't be brought there, as FTS5 moves small segments back
    // to one level. Only now: that step may have made it small. FTS5 keeps
    // each page of the index as a row of this table of its own.
    let is_small = start.query_row(
        "select not exists(select 1 from evidence_fts_data limit 1 offset ?1)",
        [pages],
        |row| row.get(0),
    )?;
    if is_small {
        start.execute(
            "insert into evidence_fts(evidence_fts) values('rebuild')",
            [],
        )?;
        end_merge(&start)?;
        start.commit()?;
        return Ok(false);
    }
    write_nothing(&start)?;
    // Negative takes every segment into the merge.
    merge_step(&start, -pages)?;
    start.commit()?;
    Ok(true)
}

/// From how many segments of a level on a write merges them: FTS5's default.
const AUTOMERGE: i64 = 4;

/// Sets `option` of the full-text index, which the database keeps, or gives
/// it the command of that name.
fn configure(connection: &Connection, option: &str, value: i64) -> rusqlite::Result<()> {
    connection.execute(
        "insert into evidence_fts(evidence_fts,rank) values(?1,?2)",
        params![option, value],
    )?;
    Ok(())
}

/// Writes new segments to the full-text index that add nothing to it.
fn write_nothing(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "insert into evidence_fts(rowid,text) values(0,'x');
         insert into evidence_fts(evidence_fts,rowid,text) values('delete',0,'x');",
    )
}

/// Has the full-text index merge up to `pages`; whether it found any to.
fn merge_step(connection: &Connection, pages: i64) -> rusqlite::Result<bool> {
    let before = connection.total_changes();
    configure(connection, "merge", pages)?;
    // How FTS5 says so.
    Ok(connection.total_changes() - before >= 2)
}
