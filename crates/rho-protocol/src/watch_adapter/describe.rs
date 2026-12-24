//! What `describe` reads and answers.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::PROTOCOL;
use crate::forge_adapter::{null_as_default, this_protocol, CustomId, Label, Note, OrLater};

/// What `describe` reads: an object with no fields yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DescribeRequest {}

/// What `describe` answers: what the adapter watches, what it asks the
/// person for, and what its items have.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Description {
    /// The version of this format the adapter speaks: `1`.
    #[serde(deserialize_with = "this_protocol::<_, PROTOCOL>")]
    #[schemars(extend("const" = PROTOCOL))]
    pub protocol: u32,
    /// What it watches, as rho shows it, such as `GitLab pipelines`.
    pub name: Label,
    /// What the person fills in, which `list` gets in `config`. Never ask
    /// for a token here: an adapter reads it from its environment. No two
    /// have one `name`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<ConfigField>>")]
    pub config: Vec<ConfigField>,
    /// What an item's `fields` hold. No two have one `name`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<ItemField>>")]
    pub fields: Vec<ItemField>,
}

/// One value the person fills in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ConfigField {
    /// Its key in `config`.
    pub name: CustomId,
    /// What a client shows beside it, such as `Project`.
    pub label: Label,
    /// A value that would do, such as `group/app`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<Note>,
    /// Whether it may stay empty. `list` then gets no such key. Absent:
    /// `false`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<bool>")]
    pub optional: bool,
}

/// One value the adapter's items have in `fields`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ItemField {
    /// Its key in an item's `fields`.
    pub name: CustomId,
    /// What a client shows beside it, such as `Commit`.
    pub label: Label,
    /// How a client shows and sorts it. rho reads a type it does not know
    /// as `string`. Absent: `string`.
    #[serde(
        default,
        rename = "type",
        deserialize_with = "null_as_default",
        skip_serializing_if = "is_text"
    )]
    #[schemars(with = "Option<OrLater<FieldType>>")]
    pub kind: OrLater<FieldType>,
}

/// What a field holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FieldType {
    #[default]
    String,
    Number,
    Boolean,
    /// A string with an RFC 3339 time.
    Time,
}

impl Default for OrLater<FieldType> {
    fn default() -> Self {
        Self::Known(FieldType::default())
    }
}

fn is_text(kind: &OrLater<FieldType>) -> bool {
    *kind == OrLater::default()
}
