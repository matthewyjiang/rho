//! What the user entered on surfaces and has not sent, by the place in a
//! surface's data model it was entered at.

use std::collections::BTreeMap;

use rho_a2ui::Pointer;
use rusqlite::{params, Transaction};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::{DraftError, DraftOwner, DraftStore};

/// Where on a session's surfaces something was entered.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct InputPlace {
    pub(crate) surface: String,
    /// In the surface's data model.
    pub(crate) path: Pointer,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SurfaceInput {
    pub(crate) value: Value,
    /// What the agent had there. Once it has something else, the input is
    /// out of date.
    pub(crate) replaced: Fingerprint,
}

/// Tells whether a value is still the same one, without keeping it: a list
/// can be long, and the agent may have put a secret in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fingerprint(String);

impl Fingerprint {
    pub(crate) fn of(value: &Value) -> Self {
        Self(hex::encode(Sha256::digest(value.to_string())))
    }
}

/// What changed at each place; `None` where nothing is kept any more.
pub(crate) type InputChanges = BTreeMap<InputPlace, Option<SurfaceInput>>;

impl DraftStore {
    /// Saves `changes` to `owner`'s inputs, and leaves its others alone:
    /// another rho may have saved them.
    pub(crate) fn save_inputs(
        &self,
        owner: &DraftOwner,
        changes: &InputChanges,
    ) -> Result<(), DraftError> {
        self.db.with_immediate_transaction(|transaction| {
            for (InputPlace { surface, path }, input) in changes {
                let path = path.to_string();
                match input {
                    Some(SurfaceInput { value, replaced }) => transaction.execute(
                        "INSERT OR REPLACE INTO surface_inputs
                         (owner, surface, path, value, replaced) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![owner.key(), surface, path, value.to_string(), replaced.0],
                    )?,
                    None => transaction.execute(
                        "DELETE FROM surface_inputs
                         WHERE owner = ?1 AND surface = ?2 AND path = ?3",
                        params![owner.key(), surface, path],
                    )?,
                };
            }
            Ok(())
        })
    }

    /// `owner`'s inputs. One that does not read is skipped.
    pub(crate) fn inputs(
        &self,
        owner: &DraftOwner,
    ) -> Result<BTreeMap<InputPlace, SurfaceInput>, DraftError> {
        let connection = self.db.open_write_connection()?;
        let mut statement = connection.prepare(
            "SELECT surface, path, value, replaced FROM surface_inputs WHERE owner = ?1",
        )?;
        let mut rows = statement.query(params![owner.key()])?;
        let mut inputs = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let [surface, path, value, replaced]: [String; 4] =
                [row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?];
            let (Ok(path), Ok(value)) = (Pointer::parse(&path), serde_json::from_str(&value))
            else {
                tracing::warn!(surface, path, "skipped a surface input that does not read");
                continue;
            };
            inputs.insert(
                InputPlace { surface, path },
                SurfaceInput {
                    value,
                    replaced: Fingerprint(replaced),
                },
            );
        }
        Ok(inputs)
    }
}

/// Drops all of `owner`'s inputs.
pub(super) fn remove(transaction: &Transaction<'_>, owner: &DraftOwner) -> Result<(), DraftError> {
    transaction.execute(
        "DELETE FROM surface_inputs WHERE owner = ?1",
        params![owner.key()],
    )?;
    Ok(())
}
