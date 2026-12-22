//! Reads the TOML files people write, and says what is wrong with one
//! without quoting it.
//!
//! Such a file can hold a secret, and an error about it ends up in logs, tool
//! results and saved conversations. `toml`'s and `toml_edit`'s own errors
//! print the line they fail on, and serde's quote the value, so neither
//! leaves this module: a [`TomlProblem`] holds only where the problem is and
//! what the file should say instead. `architecture.json` keeps other
//! production code from parsing TOML itself.

use std::{fmt, ops::Range};

use serde::de::DeserializeOwned;
use toml_edit::{Document, DocumentMut, Item, Key, Table};

/// Said of a value whose own reason would quote it.
const REFUSED: &str = "has a value rho does not take";

/// A place in a file, both counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Position {
    line: usize,
    column: usize,
}

impl Position {
    /// The place of the byte `offset` in `text`.
    pub(crate) fn at(text: &str, offset: usize) -> Self {
        let before = text.get(..offset).unwrap_or(text);
        let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
        Self {
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
        }
    }

    /// `reason`, saying it is about this place.
    pub(crate) fn mark(self, reason: impl fmt::Display) -> String {
        format!("{reason} (line {}, column {})", self.line, self.column)
    }
}

/// Why TOML text does not read. Holds none of the text but the names of
/// tables and settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TomlProblem {
    reason: String,
    at: Option<Position>,
}

impl fmt::Display for TomlProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.at {
            Some(at) => formatter.write_str(&at.mark(&self.reason)),
            None => formatter.write_str(&self.reason),
        }
    }
}

impl std::error::Error for TomlProblem {}

impl TomlProblem {
    /// The problem a parser reported as `message` about `span` of `text`.
    fn new(message: &str, text: &str, span: Option<Range<usize>>) -> Self {
        let about = span.clone().and_then(|span| text.get(span));
        Self {
            reason: reason(message, about),
            at: span.map(|span| Position::at(text, span.start)),
        }
    }

    /// This problem, of the entry at `names` as the parser's `printed` error
    /// lists them after its `message`.
    fn named(mut self, printed: &str, message: &str) -> Self {
        let names = printed.strip_prefix(message).unwrap_or_default().trim();
        if !names.is_empty() {
            self.reason = format!("{}, {names}", self.reason);
        }
        self
    }
}

/// A parser's `message` without the value it quotes. `about` is the text it
/// is about, when that is known.
///
/// Serde words a wrong value as `invalid type: string "x", expected a map`,
/// so only what it expected is kept. A name it does not know stays: that is
/// how a person finds a typo. Any other message is TOML's own, which quotes
/// nothing, or a loader's, which must not; one that does is dropped.
fn reason(message: &str, about: Option<&str>) -> String {
    const QUOTING: [&str; 4] = [
        "unknown variant ",
        "invalid type: ",
        "invalid value: ",
        "invalid length ",
    ];
    if message.starts_with("unknown field ") {
        return message.to_owned();
    }
    if let Some(quote) = QUOTING.iter().filter_map(|shape| message.find(shape)).min() {
        let context = &message[..quote];
        // The value may hold the same words, so the last ones are serde's.
        return match message[quote..].rsplit_once(", expected ") {
            Some((_, expected)) => format!("{context}expected {expected}"),
            None => format!("{context}{REFUSED}"),
        };
    }
    let quotes = about
        .map(|text| text.trim_matches(['"', '\'']))
        .is_some_and(|value| !value.is_empty() && message.contains(value));
    if quotes {
        return REFUSED.to_owned();
    }
    message.trim_end().to_owned()
}

/// `text` as a document to edit.
pub(crate) fn document(text: &str) -> Result<DocumentMut, TomlProblem> {
    text.parse()
        .map_err(|error: toml_edit::TomlError| syntax(&error, text))
}

/// `text` read as a `T`.
pub(crate) fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, TomlProblem> {
    toml::from_str(text).map_err(|error| TomlProblem::new(error.message(), text, error.span()))
}

/// `value`, part of a file read earlier, as a `T`. The problem has no place:
/// the value no longer knows it.
pub(crate) fn from_value<T: DeserializeOwned>(value: toml::Value) -> Result<T, TomlProblem> {
    value.clone().try_into().map_err(|error: toml::de::Error| {
        let problem = match toml::to_string(&value) {
            Ok(text) => reread::<T>(&text),
            // Not a table, so not a file of its own.
            Err(_) => TomlProblem {
                reason: reason(error.message(), value.as_str()),
                at: None,
            },
        };
        problem.named(&error.to_string(), error.message())
    })
}

/// `table` as a `T`. `text` is the file whose [`spanned`] document holds the
/// table, or `None` for one of no file, whose problem has no place.
pub(crate) fn from_table<T: DeserializeOwned>(
    table: Table,
    text: Option<&str>,
) -> Result<T, TomlProblem> {
    let document = DocumentMut::from(table);
    toml_edit::de::from_document(document.clone()).map_err(|error: toml_edit::de::Error| {
        let problem = match text {
            Some(text) => TomlProblem::new(error.message(), text, error.span()),
            None => reread::<T>(&document.to_string()),
        };
        problem.named(&error.to_string(), error.message())
    })
}

/// Why `text`, written from values that do not read as a `T`, does not. Read
/// as text, a problem knows what it is about, so [`reason`] can tell whether
/// it quotes that. Its place would be one in no file a person has.
fn reread<T: DeserializeOwned>(text: &str) -> TomlProblem {
    TomlProblem {
        reason: from_str::<T>(text).map_or_else(|problem| problem.reason, |_| REFUSED.to_owned()),
        at: None,
    }
}

/// `text` as a document that knows where each item sits, or `None` when it
/// does not parse.
pub(crate) fn spanned(text: &str) -> Option<Document<&str>> {
    Document::parse(text).ok()
}

/// Where `text` sets the key path `path`: its value, or its name for a table.
/// For a path the text does not hold, where the nearest table above it is.
pub(crate) fn position(text: &str, path: &[&str]) -> Option<Position> {
    let document = spanned(text)?;
    let (key, item) = entry(document.as_table(), path)?;
    let value = item.as_value().and_then(|value| value.span());
    Some(Position::at(text, value.or_else(|| key.span())?.start))
}

/// Where `text` names the key path `path`.
pub(crate) fn name_position(text: &str, path: &[&str]) -> Option<Position> {
    let document = spanned(text)?;
    let (key, _) = entry(document.as_table(), path)?;
    Some(Position::at(text, key.span()?.start))
}

/// The entry at `path`, or the nearest one above it that is there, as when a
/// required setting is missing from its table.
fn entry<'a>(root: &'a Table, path: &[&str]) -> Option<(&'a Key, &'a Item)> {
    let (first, rest) = path.split_first()?;
    let mut found = root.get_key_value(first)?;
    for name in rest {
        let below = match found.1 {
            Item::Table(table) => table.get_key_value(name),
            Item::Value(value) => value
                .as_inline_table()
                .and_then(|table| table.get_key_value(name)),
            Item::None | Item::ArrayOfTables(_) => None,
        };
        let Some(below) = below else { break };
        found = below;
    }
    Some(found)
}

fn syntax(error: &toml_edit::TomlError, text: &str) -> TomlProblem {
    TomlProblem::new(error.message(), text, error.span())
}

#[cfg(test)]
#[path = "toml_text_tests.rs"]
mod tests;
