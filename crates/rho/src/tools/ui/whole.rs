//! A surface written as the one message that builds it whole, for a client
//! that lacks the messages which built it.
//!
//! [`WholeSurface::folded`] keeps what the latest write to each part left,
//! never the messages, so its size is the surface's own however often the
//! surface was updated. Each component stays the JSON it was sent as.

use rho_a2ui::{DataModel, Pointer, PROTOCOL_VERSION};
use serde_json::{json, Map, Value};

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
                "dataModel" => surface.data = DataModel::new(value.clone()),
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

    /// The `createSurface` message that builds the surface as it stands.
    pub(crate) fn into_message(self) -> Value {
        let mut create = self.create;
        let components = self.components.into_iter().map(|(_, component)| component);
        create.insert("components".to_owned(), components.collect());
        if let Some(Value::Object(data)) = self.data.get(&Pointer::root()) {
            if !data.is_empty() {
                create.insert("dataModel".to_owned(), Value::Object(data.clone()));
            }
        }
        json!({ "version": PROTOCOL_VERSION, "createSurface": create })
    }
}
