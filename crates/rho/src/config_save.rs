//! Saving a change to a TOML file people edit too. rho's change is the
//! difference between what it read and what it made of that, so when
//! someone saved the file meanwhile, the same change is made to what they
//! saved, and both stay.

use std::{io, path::Path};

use toml_edit::{Item, TableLike};

use super::{rendered, same_value, ConfigDocument};
use crate::{
    config_writer::{ReplaceError, Replacement},
    settled_file,
};

/// Why a change was not saved.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SaveError {
    #[error(transparent)]
    Read(io::Error),
    /// Someone else is still saving the file.
    #[error("{}", settled_file::still_saving())]
    Saving,
    #[error(transparent)]
    Replace(#[from] ReplaceError),
    /// Someone changed the very key rho was changing.
    #[error("`{0}` was changed in the file meanwhile, and stays as it is there")]
    Overlap(String),
    /// What someone saved meanwhile cannot take the change.
    #[error("the file was changed meanwhile and cannot take this change: {0}")]
    Unusable(String),
}

impl SaveError {
    /// Whether the file may hold rho's change all the same.
    pub(crate) fn may_have_saved(&self) -> bool {
        matches!(self, Self::Replace(ReplaceError::Stranded { .. }))
    }
}

/// What a save changed in the file: the text it replaced, and its own. An
/// entry someone else had already set the same way is in both. No `Debug`:
/// both can hold secrets.
pub(crate) struct SavedChange {
    pub(super) before: String,
    pub(super) after: String,
}

impl SavedChange {
    /// Takes the change out of the file at `path` again, keeping what
    /// anyone else saved before or since. A file that is gone stays gone.
    pub(crate) fn take_back(&self, path: &Path) -> Result<(), SaveError> {
        if self.before == self.after {
            return Ok(());
        }
        save_change(path, &self.after, &self.before, IfGone::Leave, |_| Ok(())).map(drop)
    }
}

/// What a change does when there is no file, once a save under way is over.
#[derive(Clone, Copy)]
pub(super) enum IfGone {
    Create,
    /// Leaves it gone, since nothing is left to change.
    Leave,
}

/// Makes at `path` the change from the text `from` to the text `to`.
///
/// Usually the file still holds `from`, and `to` replaces it. Otherwise the
/// entries that differ between the two are changed in what the file holds
/// now, once `check` accepts the outcome. A save that lands while this one
/// is under way starts it over, so each turn of the loop is another
/// writer's save, waited out first ([`settled_file`]). Returns the document
/// the file then held, and what this changed in it.
pub(super) fn save_change(
    path: &Path,
    from: &str,
    to: &str,
    if_gone: IfGone,
    check: impl Fn(&ConfigDocument) -> Result<(), String>,
) -> Result<(ConfigDocument, SavedChange), SaveError> {
    loop {
        let found = settled_file::read(path).map_err(|error| match error.kind() {
            io::ErrorKind::ResourceBusy => SaveError::Saving,
            _ => SaveError::Read(error),
        })?;
        let now = found.as_deref().unwrap_or_default();
        let gone = found.is_none() && matches!(if_gone, IfGone::Leave);
        let next = if gone {
            String::new()
        } else if now == from {
            to.to_owned()
        } else {
            let doc = changed(from, to, now)?;
            check(&doc).map_err(SaveError::Unusable)?;
            doc.text()
        };
        if next == now || settled_file::replace(path, found.as_deref(), &next)? == Replacement::Done
        {
            let change = SavedChange {
                before: now.to_owned(),
                after: next,
            };
            return Ok((parse(&change.after)?, change));
        }
    }
}

fn parse(text: &str) -> Result<ConfigDocument, SaveError> {
    ConfigDocument::parse(text)
        .map_err(|problem| SaveError::Unusable(format!("it is not valid TOML: {problem}")))
}

/// `now` with the entries changed that differ between `from` and `to`.
fn changed(from: &str, to: &str, now: &str) -> Result<ConfigDocument, SaveError> {
    let (from, to, mut doc) = (parse(from)?, parse(to)?, parse(now)?);
    let mut changes = Vec::new();
    collect_changes(
        Some(from.doc.as_table()),
        to.doc.as_table(),
        doc.doc.as_table(),
        &mut Vec::new(),
        &mut changes,
    )?;
    for (path, item) in changes {
        doc.set_item_at(&path.iter().map(String::as_str).collect::<Vec<_>>(), item);
    }
    Ok(doc)
}

/// Adds to `changes` what turns `from` into `to`, entry by entry, where
/// `now` still has what `from` has.
fn collect_changes(
    from: Option<&dyn TableLike>,
    to: &dyn TableLike,
    now: &dyn TableLike,
    path: &mut Vec<String>,
    changes: &mut Vec<(Vec<String>, Option<Item>)>,
) -> Result<(), SaveError> {
    let removed = from
        .into_iter()
        .flat_map(|from| from.iter())
        .map(|(key, _)| key)
        .filter(|key| !to.contains_key(key));
    for key in to.iter().map(|(key, _)| key).chain(removed) {
        let was = from.and_then(|from| from.get(key));
        let (wanted, held) = (to.get(key), now.get(key));
        if same(was, wanted) || same(held, wanted) {
            continue;
        }
        path.push(key.to_owned());
        let tables = wanted
            .and_then(Item::as_table_like)
            .zip(held.and_then(Item::as_table_like));
        match tables {
            Some((wanted, held)) => {
                collect_changes(
                    was.and_then(Item::as_table_like),
                    wanted,
                    held,
                    path,
                    changes,
                )?;
            }
            None if same(held, was) => changes.push((path.clone(), wanted.cloned())),
            None => return Err(SaveError::Overlap(path.join("."))),
        }
        path.pop();
    }
    Ok(())
}

/// Whether two entries say the same, however their values are written.
fn same(a: Option<&Item>, b: Option<&Item>) -> bool {
    match (a, b) {
        (Some(Item::Value(a)), Some(Item::Value(b))) => same_value(a, b),
        _ => rendered(a) == rendered(b),
    }
}

#[cfg(test)]
#[path = "config_save_tests.rs"]
mod tests;
