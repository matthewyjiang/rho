use rusqlite::{Connection, TransactionBehavior};

use super::DraftError;

pub(super) const SCHEMA_VERSION: i64 = 1;

/// Slot 0 is the draft on screen, which every rho showing the owner writes. The
/// others were left there, oldest first, and wait for the next one to open it.
///
/// Attachments are a table of their own: they can be megabytes, and the
/// message beside them is written again at each keystroke.
const MIGRATION_1: &str = r#"
CREATE TABLE drafts (
    owner   TEXT NOT NULL,
    slot    INTEGER NOT NULL,
    message TEXT NOT NULL,
    PRIMARY KEY (owner, slot)
) WITHOUT ROWID;
CREATE TABLE draft_attachments (
    owner       TEXT NOT NULL,
    slot        INTEGER NOT NULL,
    -- Names this list, so a writer knows the file still has its own.
    revision    TEXT NOT NULL,
    attachments TEXT NOT NULL,
    PRIMARY KEY (owner, slot)
);
"#;

/// Not a new schema version: a rho from before it refuses a newer file, and
/// would lose its drafts over a table it never reads. Such a rho leaves the
/// rows of a session it deletes.
const SURFACE_INPUTS: &str = "
CREATE TABLE IF NOT EXISTS surface_inputs (
    owner    TEXT NOT NULL,
    surface  TEXT NOT NULL,
    path     TEXT NOT NULL,
    value    TEXT NOT NULL,
    replaced TEXT NOT NULL,
    PRIMARY KEY (owner, surface, path)
) WITHOUT ROWID;
";

pub(super) fn migrate(connection: &mut Connection) -> Result<(), DraftError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Read under the write lock: two processes may both find a new file.
    let version: i64 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(DraftError::UnsupportedSchema {
            found: version,
            supported: SCHEMA_VERSION,
        });
    }
    if version < 1 {
        transaction.execute_batch(MIGRATION_1)?;
        transaction.pragma_update(None, "user_version", 1)?;
    }
    transaction.execute_batch(SURFACE_INPUTS)?;
    transaction.commit()?;
    Ok(())
}
