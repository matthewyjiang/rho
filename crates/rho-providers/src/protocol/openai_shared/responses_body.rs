//! A Responses request body whose `input` shares the conversation's payloads.

use std::sync::Arc;

use serde::{Serialize, Serializer};
use serde_json::{json, Map, Value};

use super::user_message::{PartFormat, UserParts};
use crate::{
    model::ToolResult,
    protocol::shared_content::{Filled, UserContent},
};

/// One `input` item. Cloning shares its content.
#[derive(Clone, Debug)]
pub(crate) enum InputItem {
    Json(Arc<Value>),
    User(UserContent),
    ToolOutput(Arc<ToolResult>),
}

impl InputItem {
    /// The item's `type`, or `None` for the messages, which carry only a role.
    pub(crate) fn kind(&self) -> Option<&str> {
        match self {
            Self::Json(item) => item.get("type")?.as_str(),
            Self::User(_) => None,
            Self::ToolOutput(_) => Some("function_call_output"),
        }
    }

    pub(crate) fn role(&self) -> Option<&str> {
        match self {
            Self::Json(item) => item.get("role")?.as_str(),
            Self::User(_) => Some("user"),
            Self::ToolOutput(_) => None,
        }
    }
}

impl From<Value> for InputItem {
    fn from(item: Value) -> Self {
        Self::Json(Arc::new(item))
    }
}

/// Items of the same history entry have the same variant, so items that differ
/// in it are never equal.
impl PartialEq for InputItem {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Json(a), Self::Json(b)) => Arc::ptr_eq(a, b) || a == b,
            (Self::User(a), Self::User(b)) => a == b,
            (Self::ToolOutput(a), Self::ToolOutput(b)) => {
                Arc::ptr_eq(a, b) || (a.id == b.id && a.content == b.content)
            }
            (Self::Json(_) | Self::User(_) | Self::ToolOutput(_), _) => false,
        }
    }
}

impl Serialize for InputItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Json(item) => item.as_ref().serialize(serializer),
            Self::User(content) => {
                let item = json!({ "role": "user", "content": Value::Null });
                let parts = UserParts {
                    content,
                    format: PartFormat::Responses,
                };
                Filled::new(&item, "content", &parts).serialize(serializer)
            }
            Self::ToolOutput(result) => {
                let item = json!({
                    "type": "function_call_output",
                    "call_id": result.id,
                    "output": Value::Null,
                });
                Filled::new(&item, "output", &result.content).serialize(serializer)
            }
        }
    }
}

/// A Responses request: its members, and `input` apart from them.
///
/// `members` holds a placeholder for `input`, which keeps its place in the
/// member order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResponsesBody {
    members: Value,
    input: Vec<InputItem>,
}

impl ResponsesBody {
    /// `input` is written where `members` has it, else last.
    pub(crate) fn new(mut members: Map<String, Value>, input: Vec<InputItem>) -> Self {
        members.entry("input").or_insert(Value::Null);
        Self {
            members: Value::Object(members),
            input,
        }
    }

    /// Any member but `input`.
    pub(crate) fn get(&self, member: &str) -> Option<&Value> {
        self.members.get(member)
    }

    pub(crate) fn set(&mut self, member: &str, value: impl Into<Value>) {
        self.members[member] = value.into();
    }

    pub(crate) fn remove(&mut self, member: &str) {
        if let Some(members) = self.members.as_object_mut() {
            members.remove(member);
        }
    }

    pub(crate) fn input(&self) -> &[InputItem] {
        &self.input
    }

    pub(crate) fn insert_first_input(&mut self, item: Value) {
        self.input.insert(0, item.into());
    }

    pub(crate) fn push_input(&mut self, item: Value) {
        self.input.push(item.into());
    }

    /// The members other than `omit`.
    pub(crate) fn members_without(&self, omit: &[&str]) -> Map<String, Value> {
        self.members
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(member, _)| !omit.contains(&member.as_str()))
            .map(|(member, value)| (member.clone(), value.clone()))
            .collect()
    }
}

impl Serialize for ResponsesBody {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Filled::new(&self.members, "input", &self.input).serialize(serializer)
    }
}

#[cfg(test)]
#[path = "responses_body_test_support.rs"]
mod test_support;
