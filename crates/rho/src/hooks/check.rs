//! What a hooks file may be saved as. Each wrong entry of a file costs only
//! itself, so a file with several is fixed one at a time: a save may leave a
//! wrong entry exactly as it was, but not add or change one.

use std::path::Path;

use super::{
    catalog::project_hooks_path,
    config::{read_entries, HookConfigError},
    entries::EditedHooks,
    HookSource,
};
use crate::tools::canonical_tool_names;

/// New text for a hooks file, and what it replaces.
pub(crate) struct HooksSave<'a> {
    /// The file's text before; `None` when there is none to compare with.
    pub(crate) before: Option<&'a str>,
    /// The new text. The hooks it says were written must be right even where
    /// they stay as they were.
    pub(crate) edited: &'a EditedHooks,
}

impl HooksSave<'_> {
    /// Checks a save of the user's file at `path`, as a session loads it.
    pub(crate) fn check_user(&self, path: &Path) -> Result<(), HookConfigError> {
        self.check(path, HookSource::User, /*root*/ None)
    }

    /// Checks a save of the file of the project at `root`, as a session that
    /// trusts it loads it: each program must be named by path, and one named
    /// so must exist.
    pub(crate) fn check_project(&self, root: &Path) -> Result<(), HookConfigError> {
        self.check(
            &project_hooks_path(root),
            HookSource::Project,
            /*root*/ Some(root),
        )
    }

    /// Fails with the first wrong entry that is new, changed or written by
    /// this save. The entry itself is compared, not what is said to be wrong
    /// with it, which moves with the lines above it and with another entry of
    /// its ID. Every wrong entry is new to a file none could be read from.
    fn check(
        &self,
        path: &Path,
        source: HookSource,
        root: Option<&Path>,
    ) -> Result<(), HookConfigError> {
        let read = |text| read_entries(path, text, source, root, canonical_tool_names());
        let mut unchanged: Vec<_> = self
            .before
            .and_then(|before| read(before).ok())
            .into_iter()
            .flatten()
            .filter_map(|(table, read)| read.is_err().then_some(table))
            .collect();
        let mut written = self.edited.written.clone();
        for (table, read) in read(&self.edited.text)? {
            let id = table.get("id").and_then(toml::Value::as_str);
            let is_written = id.is_some_and(|id| written.remove(id));
            let Err(error) = read else {
                continue;
            };
            let same = unchanged
                .iter()
                .position(|before| same_table(before, &table));
            match same.filter(|_| !is_written) {
                // Each one before excuses one after, so a copy of it is new.
                Some(index) => drop(unchanged.swap_remove(index)),
                None => return Err(error),
            }
        }
        Ok(())
    }
}

/// TOML allows NaN even inside arrays and tables. Ordinary equality would
/// reject an untouched entry containing one and accept a change in zero's sign.
fn same_table(a: &toml::Table, b: &toml::Table) -> bool {
    fn same(a: &toml::Value, b: &toml::Value) -> bool {
        use toml::Value::{Array, Float, Table};
        match (a, b) {
            (Float(a), Float(b)) => a.to_bits() == b.to_bits(),
            (Table(a), Table(b)) => same_table(a, b),
            (Array(a), Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
            _ => a == b,
        }
    }
    a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same(v, w)))
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
