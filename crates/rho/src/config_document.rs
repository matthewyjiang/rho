//! `config.toml` held as a `toml_edit` document, so an edit changes only the
//! keys it names and keeps the user's comments, key order, and formatting.
//!
//! Keys are dotted paths (`web_search.openai.connection`). Reads and writes
//! walk standard tables, dotted keys, and inline tables alike.

use std::{fmt, path::Path, sync::Arc};

use anyhow::Context;
use serde::{de::DeserializeOwned, Serialize};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value};

use crate::toml_text::{self, TomlProblem};

#[path = "config_save.rs"]
mod save;
use save::{save_change, IfGone};
pub(crate) use save::{SaveError, SavedChange};

/// A parsed TOML file that keeps everything the user wrote.
#[derive(Clone, Debug, Default)]
pub(crate) struct ConfigDocument {
    doc: DocumentMut,
    /// The text it was parsed from: says where in it a problem is, and is
    /// what [`Self::save`] makes its change against.
    source: Option<Arc<str>>,
}

impl ConfigDocument {
    /// Reads `path`, waiting out a save under way ([`crate::settled_file`]).
    /// A missing file is an empty document; reading never creates one.
    pub(crate) fn read(path: &Path) -> anyhow::Result<Self> {
        Self::settled(path, crate::settled_file::read(path))
    }

    /// [`Self::read`], of a client's settings rather than `config.toml`.
    pub(crate) fn read_client(path: &Path) -> anyhow::Result<Self> {
        Self::settled(path, crate::settled_file::read_client(path))
    }

    fn settled(path: &Path, text: std::io::Result<Option<String>>) -> anyhow::Result<Self> {
        match text {
            Ok(Some(text)) => Self::parse(&text)
                .with_context(|| format!("failed to parse config file {}", path.display())),
            Ok(None) => Ok(Self::default()),
            Err(error) => {
                Err(error).with_context(|| format!("failed to read config file {}", path.display()))
            }
        }
    }

    /// The document `text` holds: for the 2.x `config.toml` this process
    /// could not upgrade on disk, the upgraded one.
    pub(crate) fn parse(text: &str) -> Result<Self, TomlProblem> {
        Ok(Self {
            doc: match super::upgrade_2x::unsaved(text) {
                Some(upgraded) => upgraded,
                None => toml_text::document(text)?,
            },
            source: Some(text.into()),
        })
    }

    /// The text this document was parsed from, while the entry at `path` is
    /// still as that text has it: a problem with an entry changed since has
    /// no place in the file a person sees.
    fn source_at(&self, path: &[&str]) -> Option<&str> {
        let source = self.source.as_deref()?;
        let parsed = Self::from(toml_text::document(source).ok()?);
        let found = |doc: &Self| {
            let (_, item) = toml_text::entry(doc.doc.as_table(), path)?;
            rendered(Some(item))
        };
        (found(&parsed)? == found(self)?).then_some(source)
    }

    /// `reason`, a problem with what the file sets at `path`, with where
    /// that is. `reason` must not quote the file.
    pub(crate) fn placed(&self, path: &[&str], reason: impl fmt::Display) -> String {
        toml_text::placed(
            self.source_at(path)
                .and_then(|source| toml_text::position(source, path)),
            reason,
        )
    }

    /// [`Self::placed`], for a problem with the name at the end of `path`.
    pub(crate) fn placed_name(&self, path: &[&str], reason: impl fmt::Display) -> String {
        toml_text::placed(
            self.source_at(path)
                .and_then(|source| toml_text::name_position(source, path)),
            reason,
        )
    }

    /// Decodes the structured table `item` at the key `key` of this
    /// document, as [`decode_table`] does. The error also says where in the
    /// file the problem is.
    pub(crate) fn decode<T: DeserializeOwned>(&self, key: &str, item: &Item) -> Result<T, String> {
        let path = key.split('.').collect::<Vec<_>>();
        let placed = self.source_at(&path).and_then(|source| {
            let document = toml_text::spanned(source)?;
            let mut item = document.as_item();
            for segment in &path {
                item = item.as_table_like()?.get(segment)?;
            }
            Some((item.clone().into_table().ok()?, source))
        });
        match placed {
            Some((table, source)) => {
                toml_text::from_table(table, Some(source)).map_err(|problem| problem.to_string())
            }
            None => decode_table(item).map_err(|error| self.placed(&path, error)),
        }
    }

    /// The file text this document writes.
    pub(crate) fn text(&self) -> String {
        self.doc.to_string()
    }

    /// The text this document was read from; empty for a missing file and a
    /// document made here.
    pub(crate) fn source(&self) -> &str {
        self.source.as_deref().unwrap_or_default()
    }

    /// Whether anything was edited since the document was read. Compared as
    /// parsed: `toml_edit` writes no `\r`, so a file with Windows line ends
    /// would always differ from its text.
    fn is_edited(&self) -> bool {
        Self::parse(self.source()).map_or(true, |read| read.text() != self.text())
    }

    /// Saves to `path` what was edited since this document was read from
    /// there. An edit someone else saved meanwhile stays: see
    /// [`save_change`], which `check` goes to. Returns the document the file
    /// then held and what the save changed in it; when nothing was edited,
    /// nothing is saved, and that is the one read.
    pub(crate) fn save(
        &self,
        path: &Path,
        check: impl Fn(&Self) -> Result<(), String>,
    ) -> Result<(Self, SavedChange), SaveError> {
        if !self.is_edited() {
            let change = SavedChange {
                before: self.source().to_owned(),
                after: self.source().to_owned(),
            };
            return Ok((self.clone(), change));
        }
        save_change(path, self.source(), &self.text(), IfGone::Create, check)
    }

    /// The change [`Self::save`] was to make to the text this was read from.
    pub(crate) fn planned_change(&self) -> SavedChange {
        SavedChange {
            before: self.source().to_owned(),
            after: self.text(),
        }
    }

    /// The item at `key`, if the file sets it.
    pub(crate) fn get(&self, key: &str) -> Option<&Item> {
        self.get_at(&key.split('.').collect::<Vec<_>>())
    }

    /// The item at the key path `path`, whose segments may hold dots, if
    /// the file sets it.
    pub(crate) fn get_at(&self, path: &[&str]) -> Option<&Item> {
        let (first, rest) = path.split_first()?;
        let mut item = self.doc.as_table().get(first)?;
        for segment in rest {
            item = item.as_table_like()?.get(segment)?;
        }
        (!item.is_none()).then_some(item)
    }

    /// [`Self::get_at`], to edit the item in place.
    pub(crate) fn get_at_mut(&mut self, path: &[&str]) -> Option<&mut Item> {
        let (first, rest) = path.split_first()?;
        let mut item = self.doc.as_table_mut().get_mut(first)?;
        for segment in rest {
            item = item.as_table_like_mut()?.get_mut(segment)?;
        }
        (!item.is_none()).then_some(item)
    }

    /// Sets the value at `key`, creating parent tables as needed. Replacing
    /// a value keeps its comments; an equal value is left as written.
    pub(crate) fn set_value(&mut self, key: &str, value: Value) {
        let (parent, leaf) = split_key(key);
        let table = self.table_mut(&parent);
        match table.get_mut(leaf) {
            Some(Item::Value(old)) => replace_value(old, value),
            Some(slot) => *slot = Item::Value(value),
            None => {
                table.insert(leaf, Item::Value(value));
            }
        }
    }

    /// Writes a structured item at `key`, editing only the entries that
    /// differ so unchanged ones keep their comments. `None` removes it.
    pub(crate) fn set_item(&mut self, key: &str, new: Option<Item>) {
        self.set_item_at(&key.split('.').collect::<Vec<_>>(), new);
    }

    /// [`Self::set_item`] at the key path `path`, whose segments may hold
    /// dots.
    pub(crate) fn set_item_at(&mut self, path: &[&str], new: Option<Item>) {
        let Some(new) = new else {
            self.remove_at(path);
            return;
        };
        let Some((&leaf, parent)) = path.split_last() else {
            return;
        };
        let table = self.table_mut(parent);
        match table.get_mut(leaf) {
            Some(existing) => merge_item(existing, new),
            None => {
                table.insert(leaf, new);
            }
        }
    }

    /// Removes `key` with its own comments, then any parent table the
    /// removal left empty, unless that table carries a comment.
    pub(crate) fn remove(&mut self, key: &str) {
        self.remove_at(&key.split('.').collect::<Vec<_>>());
    }

    /// [`Self::remove`] at the key path `path`, whose segments may hold
    /// dots.
    pub(crate) fn remove_at(&mut self, path: &[&str]) {
        remove_path(self.doc.as_table_mut(), path);
    }

    /// Every key path that holds a value or an array of tables, in file
    /// order. Tables themselves are walked, not listed.
    pub(crate) fn leaf_paths(&self) -> Vec<Vec<String>> {
        let mut leaves = Vec::new();
        collect_leaves(self.doc.as_table(), &mut Vec::new(), &mut leaves);
        leaves
    }

    /// The table at `key`, creating implicit tables on the way. A non-table
    /// item in the way is replaced.
    fn table_mut(&mut self, path: &[&str]) -> &mut dyn TableLike {
        let mut table: &mut dyn TableLike = self.doc.as_table_mut();
        let mut inline = false;
        for segment in path {
            let slot = table.entry(segment).or_insert(Item::None);
            if !slot.is_table_like() {
                *slot = empty_table(inline);
            }
            inline = inline || slot.is_inline_table();
            table = slot
                .as_table_like_mut()
                .expect("the slot was just made a table");
        }
        table
    }
}

impl From<DocumentMut> for ConfigDocument {
    fn from(doc: DocumentMut) -> Self {
        Self { doc, source: None }
    }
}

impl From<ConfigDocument> for DocumentMut {
    fn from(doc: ConfigDocument) -> Self {
        doc.doc
    }
}

/// Decodes a structured table into its serde type. The error names the
/// problem, not the key.
pub(crate) fn decode_table<T: DeserializeOwned>(item: &Item) -> Result<T, String> {
    let table = item
        .clone()
        .into_table()
        .map_err(|_| "must be a table".to_owned())?;
    toml_text::from_table(table, None).map_err(|error| error.to_string())
}

/// Encodes a serde value as a standard table, the way a person would write
/// it: nested tables get their own `[header]` instead of `{ inline }` form,
/// and a table holding only tables gets no header of its own.
pub(crate) fn encode_table<T: Serialize>(value: &T) -> anyhow::Result<Item> {
    Ok(standard_table(
        toml_edit::ser::to_document(value)?.into_table(),
    ))
}

/// `table` as a person would write it, as [`encode_table`] writes one.
pub(crate) fn standard_table(mut table: Table) -> Item {
    expand_inline_tables(&mut table);
    table.set_implicit(true);
    Item::Table(table)
}

/// The value as written, without surrounding whitespace or comments.
pub(crate) fn shown(value: &Value) -> String {
    let mut value = value.clone();
    value.decor_mut().clear();
    value.to_string()
}

/// `item` as a file holding it would read. An item's own `Display` leaves
/// out the sub-tables of an implicit table, which is most of what
/// `internal_agents` holds, so two different tables could print alike.
pub(super) fn rendered(item: Option<&Item>) -> Option<String> {
    item.map(|item| {
        let mut doc = DocumentMut::new();
        doc.insert("table", item.clone());
        doc.to_string()
    })
}

fn split_key(key: &str) -> (Vec<&str>, &str) {
    let mut segments = key.split('.').collect::<Vec<_>>();
    let leaf = segments.pop().unwrap_or(key);
    (segments, leaf)
}

fn empty_table(inline: bool) -> Item {
    if inline {
        return Item::Value(Value::InlineTable(InlineTable::new()));
    }
    let mut table = Table::new();
    table.set_implicit(true);
    Item::Table(table)
}

fn replace_value(old: &mut Value, new: Value) {
    if same_value(old, &new) {
        return;
    }
    let decor = old.decor().clone();
    *old = new;
    *old.decor_mut() = decor;
}

/// Equal values compare equal however they are quoted, spaced or commented,
/// also inside arrays and inline tables.
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(a), Value::String(b)) => a.value() == b.value(),
        (Value::Integer(a), Value::Integer(b)) => a.value() == b.value(),
        (Value::Boolean(a), Value::Boolean(b)) => a.value() == b.value(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_value(a, b))
        }
        (Value::InlineTable(a), Value::InlineTable(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| same_value(a, b)))
        }
        _ => shown(a) == shown(b),
    }
}

fn merge_item(existing: &mut Item, new: Item) {
    match new {
        Item::Value(new) => {
            if let Item::Value(old) = existing {
                replace_value(old, new);
                return;
            }
            *existing = Item::Value(new);
        }
        Item::Table(new) => {
            if let Some(old) = existing.as_table_like_mut() {
                merge_into(old, new);
                return;
            }
            *existing = Item::Table(new);
        }
        other => *existing = other,
    }
}

fn merge_into(old: &mut dyn TableLike, new: Table) {
    let stale = old
        .iter()
        .map(|(key, _)| key.to_owned())
        .filter(|key| !new.contains_key(key))
        .collect::<Vec<_>>();
    for key in stale {
        old.remove(&key);
    }
    for (key, item) in new {
        match old.get_mut(&key) {
            Some(slot) => merge_item(slot, item),
            None => {
                old.insert(&key, item);
            }
        }
    }
}

fn remove_path(table: &mut dyn TableLike, path: &[&str]) {
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        table.remove(first);
        return;
    }
    let Some(child) = table.get_mut(first) else {
        return;
    };
    let Some(child_table) = child.as_table_like_mut() else {
        return;
    };
    remove_path(child_table, rest);
    if child_table.is_empty() && carries_no_comment(child) {
        table.remove(first);
    }
}

fn carries_no_comment(item: &Item) -> bool {
    let decor = match item {
        Item::Table(table) => table.decor(),
        Item::Value(value) => value.decor(),
        Item::None | Item::ArrayOfTables(_) => return false,
    };
    [decor.prefix(), decor.suffix()]
        .into_iter()
        .flatten()
        .all(|raw| raw.as_str().is_some_and(|text| text.trim().is_empty()))
}

fn collect_leaves(table: &dyn TableLike, prefix: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    for (key, item) in table.iter() {
        prefix.push(key.to_owned());
        match item.as_table_like() {
            Some(child) => collect_leaves(child, prefix, out),
            None => out.push(prefix.clone()),
        }
        prefix.pop();
    }
}

fn expand_inline_tables(table: &mut Table) {
    for (_, item) in table.iter_mut() {
        if item.is_inline_table() {
            *item = std::mem::take(item)
                .into_table()
                .map_or_else(|item| item, Item::Table);
        }
        if let Item::Table(child) = item {
            // An empty table still needs its header, or it is not written.
            child.set_implicit(!child.is_empty());
            expand_inline_tables(child);
        }
    }
}

#[cfg(test)]
#[path = "config_document_tests.rs"]
mod tests;
