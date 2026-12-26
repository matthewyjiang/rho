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
use toml_edit::{Document, DocumentMut, Item, Key, Table, Value};

/// Said of a value whose own reason only quotes it.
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

/// `reason`, saying it is about `position` when that is known.
pub(crate) fn placed(position: Option<Position>, reason: impl fmt::Display) -> String {
    match position {
        Some(position) => position.mark(reason),
        None => reason.to_string(),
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
        formatter.write_str(&placed(self.at, &self.reason))
    }
}

impl std::error::Error for TomlProblem {}

impl TomlProblem {
    /// The problem a parser reported as `message`, which concerns `at`.
    fn new(message: &str, at: Option<Position>) -> Self {
        Self {
            reason: reason(message),
            at,
        }
    }

    /// This problem, of the entry at `names` as the parser's `printed` error
    /// lists them after its `message`. Said only for want of a place, and only
    /// when plain: a name may be what is wrong too, such as a URL with a login
    /// in it.
    fn named(mut self, printed: &str, message: &str) -> Self {
        let names = printed.strip_prefix(message).unwrap_or_default().trim();
        let plain = names
            .trim_start_matches("in ")
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '`' | '.' | '-' | '_'));
        if self.at.is_none() && !names.is_empty() && plain {
            self.reason = format!("{}, {names}", self.reason);
        }
        self
    }
}

/// A parser's `message` without the value it quotes.
///
/// Serde words a wrong value as `invalid type: string "x", expected a map`,
/// so only what it expected is kept. A name it does not know stays: that is
/// how a person finds a typo. Any other message is TOML's own, which quotes
/// nothing, or a loader's, which must not either.
fn reason(message: &str) -> String {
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
    message.trim_end().to_owned()
}

/// `text` as a document to edit.
pub(crate) fn document(text: &str) -> Result<DocumentMut, TomlProblem> {
    text.parse()
        .map_err(|error: toml_edit::TomlError| syntax(&error, text))
}

/// `text` read as a `T`.
pub(crate) fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, TomlProblem> {
    toml::from_str(text)
        .map_err(|error| TomlProblem::new(error.message(), start(text, error.span())))
}

/// `value`, part of a file read earlier, as a `T`. The problem has no place:
/// the value no longer knows it.
pub(crate) fn from_value<T: DeserializeOwned>(value: toml::Value) -> Result<T, TomlProblem> {
    value.try_into().map_err(|error: toml::de::Error| {
        TomlProblem::new(error.message(), None).named(&error.to_string(), error.message())
    })
}

/// `table` as a `T`. `text` is the file whose [`spanned`] document holds the
/// table, or `None` for one of no file, whose problem has no place.
pub(crate) fn from_table<T: DeserializeOwned>(
    table: Table,
    text: Option<&str>,
) -> Result<T, TomlProblem> {
    toml_edit::de::from_document(DocumentMut::from(table)).map_err(|error: toml_edit::de::Error| {
        let at = text.and_then(|text| start(text, error.span()));
        TomlProblem::new(error.message(), at).named(&error.to_string(), error.message())
    })
}

fn start(text: &str, span: Option<Range<usize>>) -> Option<Position> {
    span.map(|span| Position::at(text, span.start))
}

/// A text's document that knows where each item sits.
pub(crate) type Spanned<'text> = Document<&'text str>;

/// `text` as a document that knows where each item sits, or `None` when it
/// does not parse.
pub(crate) fn spanned(text: &str) -> Option<Spanned<'_>> {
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
pub(crate) fn entry<'a>(root: &'a Table, path: &[&str]) -> Option<(&'a Key, &'a Item)> {
    let (mut found, mut rest) = step(|name| root.get_key_value(name), path)?;
    while let Some((below, left)) = match found.1 {
        Item::Table(table) => step(|name| table.get_key_value(name), rest),
        Item::Value(Value::InlineTable(table)) => step(|name| table.get_key_value(name), rest),
        Item::Value(_) | Item::None | Item::ArrayOfTables(_) => None,
    } {
        (found, rest) = (below, left);
    }
    Some(found)
}

/// What `get` finds for the longest start of `path`, and the rest of it: a
/// name a person made up, such as the alias `gpt-5.5`, may hold a dot.
fn step<'a, 'p>(
    get: impl Fn(&str) -> Option<(&'a Key, &'a Item)>,
    path: &'p [&'p str],
) -> Option<((&'a Key, &'a Item), &'p [&'p str])> {
    (1..=path.len())
        .rev()
        .find_map(|end| Some((get(&path[..end].join("."))?, &path[end..])))
}

fn syntax(error: &toml_edit::TomlError, text: &str) -> TomlProblem {
    TomlProblem::new(error.message(), start(text, error.span()))
}

#[cfg(test)]
#[path = "toml_text_tests.rs"]
mod tests;
