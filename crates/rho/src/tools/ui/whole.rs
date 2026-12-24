//! A surface written as the messages that build it whole, for a client that
//! lacks the ones which built it.
//!
//! [`WholeSurface::folded`] keeps what the latest write to each part left,
//! never the messages, so its size is the surface's own however often the
//! surface was updated. Each component stays the JSON it was sent as.

use rho_a2ui::{DataModel, Pointer, PROTOCOL_VERSION};
use serde_json::{json, Map, Value};

/// How deep data may nest in a message, as the A2UI processor limits a
/// write's value. Writes by path can nest a data model deeper, and one deep
/// enough would be a line that no client parses.
const MAX_DATA_DEPTH: usize = 50;

/// A surface as some messages left it.
pub(crate) struct WholeSurface {
    /// The body of its `createSurface` but its components and data: its id,
    /// catalog, data model setting and metadata.
    create: Map<String, Value>,
    /// Each component as last written, by id, in the order they arrived.
    components: Map<String, Value>,
    data: DataModel,
}

impl WholeSurface {
    /// The surface `messages`, all about it and accepted by the session's
    /// surfaces, leave, oldest first: `None` when they end with it deleted,
    /// or never create it.
    pub(crate) fn folded<'a>(messages: impl IntoIterator<Item = &'a Value>) -> Option<Self> {
        let mut surface: Option<Self> = None;
        for message in messages {
            if let Some(create) = message.get("createSurface").and_then(Value::as_object) {
                surface = Some(Self::created(create));
            } else if message.get("deleteSurface").is_some() {
                surface = None;
            } else if let Some(surface) = &mut surface {
                surface.update(message);
            }
        }
        surface
    }

    fn created(body: &Map<String, Value>) -> Self {
        let mut surface = Self {
            create: Map::new(),
            components: Map::new(),
            data: DataModel::default(),
        };
        for (key, value) in body {
            match key.as_str() {
                "components" => surface.write_components(value),
                // As a client reads it: a null here is no value.
                "dataModel" => {
                    let data = value.as_object().into_iter().flatten();
                    let data = data.filter(|(_, value)| !value.is_null());
                    let data = data.map(|(key, value)| (key.clone(), value.clone()));
                    surface.data = DataModel::new(Value::Object(data.collect()));
                }
                _ => {
                    surface.create.insert(key.clone(), value.clone());
                }
            }
        }
        surface
    }

    fn update(&mut self, message: &Value) {
        if let Some(components) = message.pointer("/updateComponents/components") {
            self.write_components(components);
        }
        if let Some(write) = message.get("updateDataModel") {
            let path = write.get("path").and_then(Value::as_str).unwrap_or("/");
            let value = write.get("value").cloned().unwrap_or_default();
            // The session's surfaces took this write, so it succeeds here.
            if let Ok(path) = Pointer::from_wire(path) {
                let _ = self.data.set(&path, value);
            }
        }
    }

    fn write_components(&mut self, components: &Value) {
        for component in components.as_array().into_iter().flatten() {
            if let Some(id) = component.get("id").and_then(Value::as_str) {
                self.components.insert(id.to_owned(), component.clone());
            }
        }
    }

    /// The messages that build the surface as it stands: its
    /// `createSurface`, then its data, if any. The data is a write of its
    /// own, since `createSurface` refuses keys that a write to the root
    /// takes, as `constructor`. `None`, logged, when the data nests past
    /// [`MAX_DATA_DEPTH`].
    pub(crate) fn into_messages(self) -> Option<Vec<Value>> {
        let surface = self.create.get("surfaceId").cloned();
        let mut create = self.create;
        let components = self.components.into_iter().map(|(_, component)| component);
        create.insert("components".to_owned(), components.collect());
        let mut messages = vec![json!({ "version": PROTOCOL_VERSION, "createSurface": create })];
        let data = self.data.get(&Pointer::root());
        if data.is_some_and(|data| nests_past(data, MAX_DATA_DEPTH)) {
            tracing::warn!(
                limit = MAX_DATA_DEPTH,
                "a client gets a surface's update alone: its data nests past MAX_DATA_DEPTH"
            );
            return None;
        }
        if let Some(data) = data.filter(|data| data.as_object().is_none_or(|map| !map.is_empty())) {
            messages.push(json!({
                "version": PROTOCOL_VERSION,
                "updateDataModel": { "surfaceId": surface, "path": "/", "value": data },
            }));
        }
        Some(messages)
    }
}

/// The message that deletes `surface`; for a client without it, no change.
pub(crate) fn deletion(surface: &str) -> Value {
    json!({ "version": PROTOCOL_VERSION, "deleteSurface": { "surfaceId": surface } })
}

/// Whether `value` holds a value more than `levels` containers deep.
fn nests_past(value: &Value, levels: usize) -> bool {
    let inner = |value| levels == 0 || nests_past(value, levels - 1);
    match value {
        Value::Array(items) => items.iter().any(inner),
        Value::Object(members) => members.values().any(inner),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}
