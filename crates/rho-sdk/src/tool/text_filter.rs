//! Host rewriting of the text tools produce, before the runtime keeps it.
//!
//! A host installs one [`ToolTextFilter`] with
//! [`crate::RhoBuilder::tool_text_filter_shared`]. The runtime's
//! authorization services carry it to every call they run, child tool hosts'
//! calls included: progress passes it as the tool sends it, and the result
//! or error as the tool returns it, so what the filter removes never reaches
//! history, events, hooks, or the model. Each type that carries tool text
//! owns the walk over its own fields (`filter_text` beside its definition);
//! this module holds the trait and the shared mechanics.

use std::{borrow::Cow, fmt, sync::Arc};

use serde_json::Value;

/// Rewrites text a tool produced before the runtime records it, streams it to
/// the host, or hands it to hooks: a host keeps values it gave tools, such as
/// secrets, out of the conversation this way.
///
/// The runtime calls it on every string of a running tool's progress,
/// output, and error: content, structured content, process streams, and
/// presentation metadata. It does not see what a tool's `prepare` returns
/// (start metadata or a preparation error), which should come from the
/// call's arguments alone. Each call sees one string, so text a tool already
/// cut, such as a streamed tail or a bounded window, can split a match and
/// show part of it. Implementors must be cheap, must not block, and must
/// return [`Cow::Borrowed`] when nothing changes. It must be
/// [`RefUnwindSafe`](std::panic::RefUnwindSafe), as the progress senders that
/// carry it are.
pub trait ToolTextFilter: Send + Sync + std::panic::RefUnwindSafe {
    /// `text` as the runtime should keep it.
    fn filter<'a>(&self, text: &'a str) -> Cow<'a, str>;
}

/// The filter a runtime applies, shared by every call it runs.
#[derive(Clone)]
pub(crate) struct TextFilter(Arc<dyn ToolTextFilter>);

impl TextFilter {
    pub(crate) fn new(filter: Arc<dyn ToolTextFilter>) -> Self {
        Self(filter)
    }

    /// `text`, filtered, reusing its allocation when nothing changed.
    pub(crate) fn string(&self, text: String) -> String {
        match self.0.filter(&text) {
            Cow::Borrowed(_) => text,
            Cow::Owned(filtered) => filtered,
        }
    }

    /// `text`, filtered, sharing it when nothing changed.
    pub(crate) fn shared(&self, text: Arc<str>) -> Arc<str> {
        match self.0.filter(&text) {
            Cow::Borrowed(_) => text,
            Cow::Owned(filtered) => filtered.into(),
        }
    }

    /// Every string in `value`, keys included, filtered.
    pub(crate) fn json(&self, value: Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.string(text)),
            Value::Array(items) => {
                Value::Array(items.into_iter().map(|item| self.json(item)).collect())
            }
            Value::Object(entries) => Value::Object(
                entries
                    .into_iter()
                    .map(|(key, item)| (self.string(key), self.json(item)))
                    .collect(),
            ),
            scalar @ (Value::Null | Value::Bool(_) | Value::Number(_)) => scalar,
        }
    }

    /// A tool call's result, every string filtered.
    pub(crate) fn result(
        &self,
        result: Result<super::ToolOutput, super::ToolError>,
    ) -> Result<super::ToolOutput, super::ToolError> {
        match result {
            Ok(output) => Ok(output.filter_text(self)),
            Err(error) => Err(error.filter_text(self)),
        }
    }
}

impl fmt::Debug for TextFilter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TextFilter")
    }
}

#[cfg(test)]
#[path = "text_filter_tests.rs"]
mod tests;
