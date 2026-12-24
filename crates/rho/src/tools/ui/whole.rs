//! A surface written as the messages that build it whole, for a client that
//! lacks the ones which built it.
//!
//! It holds what the latest write to each part left, never the messages, so
//! its size is that of what a client draws, however often the surface was
//! updated. Each component stays the JSON it was sent as.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, PoisonError},
};

use rho_a2ui::{
    Catalog, Functions, MessageProcessor, Pointer, Surface, Validation, PROTOCOL_VERSION,
};
use serde_json::{json, Map, Value};

use super::reach::reached;

/// How deep data may nest in a message, as the A2UI processor limits a
/// write's value. Writes by path can nest a data model deeper, and one deep
/// enough would be a line that no client parses.
const MAX_DATA_DEPTH: usize = 50;

/// Applies messages the session's surfaces accepted before. One for the
/// process, since compiling the catalog costs more than what it reads here;
/// it holds a surface only while [`whole_surface`] runs.
static READER: LazyLock<Mutex<MessageProcessor>> = LazyLock::new(|| {
    let mut reader = MessageProcessor::new(Validation::Skip);
    reader
        .add_catalog(Catalog::basic().clone(), Functions::basic())
        .expect("the basic catalog compiles");
    Mutex::new(reader)
});

/// The messages that build `surface` as `messages` leave it, all of them
/// about it, accepted by the session's surfaces, and oldest first from one
/// that creates it: its `createSurface`, with only the components its root
/// reaches, then its data, if any. Only its deletion when they leave none.
/// `None`, logged, when its data nests past [`MAX_DATA_DEPTH`].
pub(crate) fn whole_surface<'a>(
    surface: &str,
    messages: impl IntoIterator<Item = &'a Value>,
) -> Option<Vec<Value>> {
    let gone = deletion(surface);
    let mut reader = READER.lock().unwrap_or_else(PoisonError::into_inner);
    // Empty already, unless a panic ended the call before.
    let _ = reader.process(&gone);
    let mut created = None;
    let mut written = HashMap::new();
    for message in messages {
        let _ = reader.process(message);
        if message.get("deleteSurface").is_some() {
            written.clear();
        }
        let create = message.get("createSurface").and_then(Value::as_object);
        created = create.or(created);
        let update = message.get("updateComponents").and_then(Value::as_object);
        let components = create.or(update).and_then(|body| body.get("components"));
        for component in components.and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = component.get("id").and_then(Value::as_str) {
                written.insert(id, component);
            }
        }
    }
    let built = match (reader.surface(surface), created) {
        (Some(shown), Some(created)) => built(shown, created, &written),
        (None, _) | (_, None) => Some(vec![gone.clone()]),
    };
    let _ = reader.process(&gone);
    built
}

/// The messages that build `shown`, which the body `created` created and
/// whose components were last `written` so.
fn built(
    shown: &Surface,
    created: &Map<String, Value>,
    written: &HashMap<&str, &Value>,
) -> Option<Vec<Value>> {
    let reached = reached(shown);
    let components = shown
        .components()
        .iter()
        .filter(|component| reached.contains(component.id()))
        .filter_map(|component| written.get(component.id()).copied().cloned())
        .collect();
    let mut create = created.clone();
    create.remove("dataModel");
    create.insert("components".to_owned(), components);
    let mut messages = vec![json!({ "version": PROTOCOL_VERSION, "createSurface": create })];
    let data = shown.data().get(&Pointer::root());
    if data.is_some_and(|data| nests_past(data, MAX_DATA_DEPTH)) {
        tracing::warn!(
            limit = MAX_DATA_DEPTH,
            "a client gets a surface's update alone: its data nests past MAX_DATA_DEPTH"
        );
        return None;
    }
    // A write of its own, since `createSurface` refuses keys that a write to
    // the root takes, as `constructor`.
    if let Some(data) = data.filter(|data| data.as_object().is_none_or(|map| !map.is_empty())) {
        messages.push(json!({
            "version": PROTOCOL_VERSION,
            "updateDataModel": { "surfaceId": shown.id(), "path": "/", "value": data },
        }));
    }
    Some(messages)
}

/// The message that deletes `surface`; for a client without it, no change.
pub(crate) fn deletion(surface: &str) -> Value {
    json!({ "version": PROTOCOL_VERSION, "deleteSurface": { "surfaceId": surface } })
}

/// Whether `value` nests more than `levels` objects and lists.
fn nests_past(value: &Value, levels: usize) -> bool {
    match value {
        Value::Array(items) => levels == 0 || items.iter().any(|item| nests_past(item, levels - 1)),
        Value::Object(members) => {
            levels == 0
                || members
                    .values()
                    .any(|member| nests_past(member, levels - 1))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

#[cfg(test)]
#[path = "whole_tests.rs"]
mod tests;
