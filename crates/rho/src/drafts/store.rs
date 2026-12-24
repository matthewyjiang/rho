use std::{path::PathBuf, sync::Arc};

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::sqlite_support::{OwnerOnlySqlite, ParentDirectoryPrivacy};

use super::{migrations, Draft, DraftAttachment, DraftError, DraftMessage, DraftOwner};

/// The drafts database. Rho processes write it concurrently through WAL.
#[derive(Clone, Debug)]
pub(crate) struct DraftStore {
    db: OwnerOnlySqlite,
}

impl DraftStore {
    /// Opens or creates the database at `path`, readable by its owner alone.
    pub(crate) fn open(path: impl Into<PathBuf>) -> Result<Self, DraftError> {
        Ok(Self {
            db: OwnerOnlySqlite::open(
                path,
                ParentDirectoryPrivacy::PreserveExisting,
                migrations::migrate,
            )?,
        })
    }

    /// Opens the database at `path`, or `None` while there is none.
    pub(crate) fn open_existing(path: impl Into<PathBuf>) -> Result<Option<Self>, DraftError> {
        Ok(OwnerOnlySqlite::open_existing(
            path,
            ParentDirectoryPrivacy::PreserveExisting,
            migrations::migrate,
        )?
        .map(|db| Self { db }))
    }

    /// Saves `message` as `owner`'s draft on screen, with `attachments`,
    /// which `revision` names: they are written only when the file has
    /// another list, as after another rho saved the same owner's draft.
    pub(crate) fn save(
        &self,
        owner: &DraftOwner,
        message: &DraftMessage,
        revision: &str,
        attachments: &[DraftAttachment],
    ) -> Result<(), DraftError> {
        self.db.with_immediate_transaction(|transaction| {
            write(transaction, owner, SHOWN, message, revision, attachments)
        })
    }

    /// Saves `draft`, which was on screen, as one `owner` was left with: no
    /// rho that still shows the owner writes over it, and the next to open it
    /// takes it. One left there twice, as by two rhos that both opened it, is
    /// kept once.
    pub(crate) fn leave(&self, owner: &DraftOwner, draft: &Draft) -> Result<(), DraftError> {
        self.db.with_immediate_transaction(|transaction| {
            let Saved { left, shown } = read(transaction, owner)?;
            // Another rho's may be there instead.
            if shown.as_ref() == Some(draft) {
                remove(transaction, owner, Slots::Shown)?;
            }
            if left.iter().any(|(_, left)| left == draft) {
                return Ok(());
            }
            let slot = left.last().map_or(SHOWN, |(slot, _)| *slot) + 1;
            write_new(transaction, owner, slot, draft)
        })
    }

    /// Makes `owner`'s draft on screen, if there is one, the last it was left
    /// with.
    pub(crate) fn set_aside(&self, owner: &DraftOwner) -> Result<(), DraftError> {
        self.db.with_immediate_transaction(|transaction| {
            let last: Option<i64> = transaction.query_row(
                "SELECT MAX(slot) FROM drafts WHERE owner = ?1",
                params![owner.key()],
                |row| row.get(0),
            )?;
            let slot = last.unwrap_or(SHOWN) + 1;
            for table in ["drafts", "draft_attachments"] {
                transaction.execute(
                    &format!("UPDATE {table} SET slot = ?3 WHERE owner = ?1 AND slot = ?2"),
                    params![owner.key(), SHOWN, slot],
                )?;
            }
            Ok(())
        })
    }

    /// `owner`'s draft for a rho that opens it, on screen from here on: those
    /// it was left with, then what was on screen last, made one by `join`.
    pub(crate) fn take(
        &self,
        owner: &DraftOwner,
        join: impl FnMut(Draft, Draft) -> Draft,
    ) -> Result<Option<Draft>, DraftError> {
        self.db.with_immediate_transaction(|transaction| {
            let Saved { left, shown } = read(transaction, owner)?;
            if left.is_empty() {
                return Ok(shown);
            }
            let left = left.into_iter().map(|(_, draft)| draft);
            let whole = left.chain(shown).reduce(join);
            if let Some(whole) = &whole {
                remove(transaction, owner, Slots::All)?;
                write_new(transaction, owner, SHOWN, whole)?;
            }
            Ok(whole)
        })
    }

    /// `owner`'s draft on screen last, for when [`Self::take`] cannot write.
    /// Those it was left with wait for the next to open it.
    pub(crate) fn shown(&self, owner: &DraftOwner) -> Result<Option<Draft>, DraftError> {
        Ok(read(&self.db.open_write_connection()?, owner)?.shown)
    }

    /// Drops the drafts of `owners`, those that have one.
    pub(crate) fn remove<'a>(
        &self,
        owners: impl IntoIterator<Item = &'a DraftOwner>,
    ) -> Result<(), DraftError> {
        self.db.with_immediate_transaction(|transaction| {
            owners
                .into_iter()
                .try_for_each(|owner| remove(transaction, owner, Slots::All))
        })
    }

    /// Drops `owner`'s draft on screen, and none it was left with.
    pub(crate) fn clear(&self, owner: &DraftOwner) -> Result<(), DraftError> {
        self.db
            .with_immediate_transaction(|transaction| remove(transaction, owner, Slots::Shown))
    }
}

/// The slot of the draft on screen.
const SHOWN: i64 = 0;

/// `owner`'s drafts in the file.
struct Saved {
    /// With their slots, oldest first.
    left: Vec<(i64, Draft)>,
    shown: Option<Draft>,
}

enum Slots {
    All,
    Shown,
}

/// Writes `draft` to a slot that is empty. No rho has written it on screen
/// yet, so its attachments go by no revision one knows.
fn write_new(
    transaction: &Transaction<'_>,
    owner: &DraftOwner,
    slot: i64,
    draft: &Draft,
) -> Result<(), DraftError> {
    write(
        transaction,
        owner,
        slot,
        &draft.message,
        "",
        &draft.attachments,
    )
}

fn write(
    transaction: &Transaction<'_>,
    owner: &DraftOwner,
    slot: i64,
    message: &DraftMessage,
    revision: &str,
    attachments: &[DraftAttachment],
) -> Result<(), DraftError> {
    transaction.execute(
        "INSERT INTO drafts (owner, slot, message) VALUES (?1, ?2, ?3)
         ON CONFLICT (owner, slot) DO UPDATE SET message = excluded.message",
        params![owner.key(), slot, serde_json::to_string(message)?],
    )?;
    let saved: Option<String> = transaction
        .query_row(
            "SELECT revision FROM draft_attachments WHERE owner = ?1 AND slot = ?2",
            params![owner.key(), slot],
            |row| row.get(0),
        )
        .optional()?;
    if saved.as_deref() != Some(revision) {
        transaction.execute(
            "INSERT OR REPLACE INTO draft_attachments (owner, slot, revision, attachments)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                owner.key(),
                slot,
                revision,
                serde_json::to_string(attachments)?
            ],
        )?;
    }
    Ok(())
}

fn read(connection: &Connection, owner: &DraftOwner) -> Result<Saved, DraftError> {
    let mut rows = connection.prepare(
        "SELECT slot, message, attachments FROM drafts
         LEFT JOIN draft_attachments USING (owner, slot)
         WHERE owner = ?1 ORDER BY slot",
    )?;
    let rows = rows.query_map(params![owner.key()], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    let mut saved = Saved {
        left: Vec::new(),
        shown: None,
    };
    for row in rows {
        let (slot, message, attachments): (i64, String, Option<String>) = row?;
        let attachments = match attachments {
            Some(attachments) => serde_json::from_str(&attachments)?,
            None => Vec::new(),
        };
        let draft = Draft {
            message: serde_json::from_str(&message)?,
            attachments: Arc::new(attachments),
        };
        if slot == SHOWN {
            saved.shown = Some(draft);
        } else {
            saved.left.push((slot, draft));
        }
    }
    Ok(saved)
}

/// Drops `owner`'s drafts in `slots`.
fn remove(
    transaction: &Transaction<'_>,
    owner: &DraftOwner,
    slots: Slots,
) -> Result<(), DraftError> {
    for table in ["drafts", "draft_attachments"] {
        match slots {
            Slots::All => transaction.execute(
                &format!("DELETE FROM {table} WHERE owner = ?1"),
                params![owner.key()],
            )?,
            Slots::Shown => transaction.execute(
                &format!("DELETE FROM {table} WHERE owner = ?1 AND slot = ?2"),
                params![owner.key(), SHOWN],
            )?,
        };
    }
    Ok(())
}
