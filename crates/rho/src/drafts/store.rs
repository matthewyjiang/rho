use std::{path::PathBuf, sync::Arc};

use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};

use crate::sqlite_support::{OwnerOnlySqlite, ParentDirectoryPrivacy};

use super::{inputs, migrations, Draft, DraftAttachment, DraftError, DraftMessage, DraftOwner};

/// The drafts database. Rho processes write it concurrently through WAL.
#[derive(Clone, Debug)]
pub(crate) struct DraftStore {
    pub(super) db: OwnerOnlySqlite,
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
            let Saved { left, shown, next } = read(transaction, owner)?;
            // Another rho's may be there instead.
            if shown.is_ok_and(|shown| shown.as_ref() == Some(draft)) {
                remove(transaction, owner, Slots::One(SHOWN))?;
            }
            if left.iter().any(|(_, left)| left == draft) {
                return Ok(());
            }
            write_new(transaction, owner, next, draft)
        })
    }

    /// Makes `owner`'s draft on screen, if there is one, the last it was left
    /// with, unless it is one of `known`.
    pub(crate) fn set_aside(&self, owner: &DraftOwner, known: &[Draft]) -> Result<(), DraftError> {
        self.db.with_immediate_transaction(|transaction| {
            let Saved { shown, next, .. } = read(transaction, owner)?;
            match shown {
                Ok(Some(shown)) if known.contains(&shown) => Ok(()),
                Ok(_) | Err(_) => move_shown(transaction, owner, next),
            }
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
            let Saved { left, shown, next } = read(transaction, owner)?;
            let shown = match shown {
                Ok(shown) => shown,
                Err(_) => {
                    // The next save must not write over it.
                    move_shown(transaction, owner, next)?;
                    None
                }
            };
            if left.is_empty() {
                return Ok(shown);
            }
            for slot in left.iter().map(|(slot, _)| *slot).chain([SHOWN]) {
                remove(transaction, owner, Slots::One(slot))?;
            }
            let left = left.into_iter().map(|(_, draft)| draft);
            let whole = left.chain(shown).reduce(join);
            if let Some(whole) = &whole {
                write_new(transaction, owner, SHOWN, whole)?;
            }
            Ok(whole)
        })
    }

    /// `owner`'s draft on screen last, for when [`Self::take`] cannot write.
    /// Those it was left with wait for the next to open it.
    pub(crate) fn shown(&self, owner: &DraftOwner) -> Result<Option<Draft>, DraftError> {
        read(&self.db.open_write_connection()?, owner)?.shown
    }

    /// Drops the drafts of `owners` and what they entered on surfaces.
    pub(crate) fn remove<'a>(
        &self,
        owners: impl IntoIterator<Item = &'a DraftOwner>,
    ) -> Result<(), DraftError> {
        self.db.with_immediate_transaction(|transaction| {
            owners.into_iter().try_for_each(|owner| {
                remove(transaction, owner, Slots::All)?;
                inputs::remove(transaction, owner)
            })
        })
    }

    /// Drops `owner`'s draft on screen, and none it was left with.
    pub(crate) fn clear(&self, owner: &DraftOwner) -> Result<(), DraftError> {
        self.db
            .with_immediate_transaction(|transaction| remove(transaction, owner, Slots::One(SHOWN)))
    }
}

/// The slot of the draft on screen.
const SHOWN: i64 = 0;

/// `owner`'s drafts in the file.
struct Saved {
    /// With their slots, oldest first.
    left: Vec<(i64, Draft)>,
    /// Or why it does not read.
    shown: Result<Option<Draft>, DraftError>,
    /// The first slot after all of them.
    next: i64,
}

enum Slots {
    All,
    One(i64),
}

/// Makes `owner`'s draft on screen one it was left with, in the empty `slot`.
fn move_shown(
    transaction: &Transaction<'_>,
    owner: &DraftOwner,
    slot: i64,
) -> Result<(), DraftError> {
    for table in ["drafts", "draft_attachments"] {
        transaction.execute(
            &format!("UPDATE {table} SET slot = ?3 WHERE owner = ?1 AND slot = ?2"),
            params![owner.key(), SHOWN, slot],
        )?;
    }
    Ok(())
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

/// One it was left with that does not read stays in its slot, and is not
/// among them.
fn read(connection: &Connection, owner: &DraftOwner) -> Result<Saved, DraftError> {
    let mut statement = connection.prepare(
        "SELECT slot, message, attachments FROM drafts
         LEFT JOIN draft_attachments USING (owner, slot)
         WHERE owner = ?1 ORDER BY slot",
    )?;
    let mut rows = statement.query(params![owner.key()])?;
    let mut saved = Saved {
        left: Vec::new(),
        shown: Ok(None),
        next: SHOWN + 1,
    };
    while let Some(row) = rows.next()? {
        let slot: i64 = row.get(0)?;
        saved.next = slot + 1;
        let draft = parse(row);
        if let Err(error) = &draft {
            tracing::warn!(%error, slot, "skipped a draft that does not read");
        }
        if slot == SHOWN {
            saved.shown = draft.map(Some);
        } else if let Ok(draft) = draft {
            saved.left.push((slot, draft));
        }
    }
    Ok(saved)
}

fn parse(row: &Row<'_>) -> Result<Draft, DraftError> {
    let message: String = row.get(1)?;
    let attachments: Option<String> = row.get(2)?;
    let attachments = match attachments {
        Some(attachments) => serde_json::from_str(&attachments)?,
        None => Vec::new(),
    };
    Ok(Draft {
        message: serde_json::from_str(&message)?,
        attachments: Arc::new(attachments),
    })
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
            Slots::One(slot) => transaction.execute(
                &format!("DELETE FROM {table} WHERE owner = ?1 AND slot = ?2"),
                params![owner.key(), slot],
            )?,
        };
    }
    Ok(())
}
