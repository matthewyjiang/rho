//! What `list` reads and answers, except its flows ([`super::Flow`]).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;

use super::{
    text::{line, one_line, optional_line, optional_text},
    Cursor, Flow, Id, FLOWS_MAX,
};
use crate::forge_adapter::{null_as_default, Timestamp, WebUrl};

/// What `list` reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ListRequest {
    /// What the person filled in, by the names of `describe`'s `config`.
    pub config: BTreeMap<String, String>,
    /// The last `cursor` the adapter gave for this `config`. `null` when
    /// there is none: list from the start.
    pub cursor: Option<Cursor>,
}

impl ListRequest {
    pub fn new(config: BTreeMap<String, String>, cursor: Option<Cursor>) -> Self {
        Self { config, cursor }
    }
}

/// What `list` answers: what is there now. A read is one call, or several
/// while `more` is true.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(extend("allOf" = [
    json!({ "properties": { "error": { "type": "null" } } }),
    json!({ "anyOf": [
        { "required": ["items"], "properties": { "items": { "type": "array" } } },
        { "required": ["unchanged"], "properties": { "unchanged": { "const": true } } },
    ] }),
    json!({
        "if": { "required": ["more"], "properties": { "more": { "const": true } } },
        "then": { "required": ["cursor"], "properties": { "cursor": { "type": "string" } } },
    }),
]))]
#[non_exhaustive]
pub struct Listing {
    /// The things to look at, `[]` when there are none. Required unless
    /// `unchanged` is true. No two have one `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Item>>,
    /// Things that move through stages, such as pipelines. Absent when the
    /// adapter has none. At most 200, and no two have one `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = FLOWS_MAX))]
    pub flows: Option<Vec<Flow>>,
    /// Whether this read lists every item that is open or failing, and
    /// every flow. One that rho knew and that is not in it is then no longer
    /// listed. The last call of a read says it for all of them. Absent:
    /// `false`, and rho keeps what it knew.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<bool>")]
    pub complete: bool,
    /// What the next call gets as its `cursor`. Without one it gets `null`,
    /// except after `unchanged`, when it gets the last one again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
    /// Whether this read goes on: rho calls again with `cursor`, which is
    /// then required. Absent: `false`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<bool>")]
    pub more: bool,
    /// Whether nothing changed since the read that gave the request's
    /// `cursor`, as an HTTP 304 says. rho then keeps all it knew, so the
    /// answer has no items or flows and no `more`. Absent: `false`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<bool>")]
    pub unchanged: bool,
    /// What the person should know about an answer that is not whole, such
    /// as a build that was asked for and not found. On one line.
    #[serde(
        default,
        deserialize_with = "optional_line",
        skip_serializing_if = "Option::is_none"
    )]
    pub warning: Option<String>,
}

/// One thing to look at, such as an issue, a ticket or a failing workflow.
/// Given again, it replaces what rho knew of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Item {
    /// The same for the same thing on every read: an issue's number, or a
    /// workflow with its branch and what started it, never a single run.
    pub id: Id,
    /// On one line.
    #[serde(deserialize_with = "line")]
    pub title: String,
    pub state: ItemState,
    /// How bad it is. Absent when the source does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<Severity>,
    /// Changes when there is news about it, such as a comment or another
    /// failed run. Leave out of it what the signed-in account wrote, or an
    /// agent's own comment is news to it. Absent when there is no news to
    /// tell of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<Id>,
    /// Its page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<WebUrl>,
    /// When it was opened, failed or passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
    /// When it last failed, also when it passes now, and the same on every
    /// read until it fails again. A `passing` item with a later one than rho
    /// stored for its `id` failed and passed again between two reads. For an
    /// `id` rho has no record of, that is one later than the last read that
    /// finished, less 10 minutes. The first read only sets the start.
    /// Absent when it did not fail, or the source does not say: rho keeps
    /// the one it stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_at: Option<Timestamp>,
    /// What an agent should read about it, such as the issue's description.
    /// Up to 4096 characters: rho cuts a longer one.
    #[serde(
        default,
        deserialize_with = "optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub text: Option<String>,
    /// The stage it is about. Its flow may be in another answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeRef>,
    /// Its values for `describe`'s `fields`. rho ignores one `describe` does
    /// not name.
    #[serde(
        default,
        deserialize_with = "fields",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    #[schemars(with = "Option<BTreeMap<String, Option<FieldValue>>>")]
    pub fields: BTreeMap<String, FieldValue>,
}

/// A stage of a flow.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct NodeRef {
    /// The flow's `id`.
    pub flow: Id,
    /// The node's `id` in it.
    pub node: Id,
}

/// Where an item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ItemState {
    Open,
    Closed,
    Failing,
    Passing,
    /// It ended without a verdict, as a cancelled run does. rho keeps the
    /// last one.
    Unknown,
}

/// How bad an item is, the worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Severity {
    /// It would wake someone up.
    Critical,
    High,
    Medium,
    Low,
}

/// One value of an item's `fields`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    untagged,
    expecting = "a field is a string, a number, true, false or null"
)]
#[non_exhaustive]
pub enum FieldValue {
    Boolean(bool),
    Number(serde_json::Number),
    /// On one line. Also a time.
    String(String),
}

fn fields<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, FieldValue>, D::Error> {
    let fields: Option<BTreeMap<String, Option<FieldValue>>> = Option::deserialize(deserializer)?;
    Ok(fields
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(name, value)| {
            let value = match value? {
                FieldValue::String(text) => FieldValue::String(one_line(text)),
                other => other,
            };
            Some((name, value))
        })
        .collect())
}
