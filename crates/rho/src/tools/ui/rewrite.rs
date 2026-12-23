//! A `ui` update whose new tree leaves out components that earlier calls
//! showed, shown as its surface created again without them.
//!
//! A2UI v1.0 has no message that removes a component, and a strict
//! processor refuses a surface whose root does not reach every component.
//! So the host applies a call with [`APPLYING`], which takes such
//! components, then asks [`orphans`]: a call that leaves one of its own
//! components unreached is refused, as a strict processor refuses it, and
//! one that leaves only earlier components unreached is shown as
//! [`recreated`] writes it. Clients get standard messages either way, and
//! after any call the host accepts its processor holds no component that
//! its surface's root does not reach.

use std::collections::{HashMap, HashSet};

use rho_a2ui::{
    ChildList, Component, MessageProcessor, Pointer, Property, Surface, Validation,
    ValidationConfig, PROTOCOL_VERSION,
};
use serde_json::{json, Map, Value};

/// How the host applies a call's messages: strictly, except that it takes
/// components the root does not reach, for [`orphans`] to judge.
pub(super) const APPLYING: Validation = Validation::Check(ValidationConfig {
    allow_orphans: true,
    ..ValidationConfig::STRICT
});

/// The id of the component a surface is drawn from.
const ROOT: &str = "root";

/// What a call's messages left on their surface that its root does not
/// reach.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Orphans {
    None,
    /// A component the call itself defines, by id: the call's error.
    Own(String),
    /// Components only earlier calls defined.
    Earlier,
}

/// What `messages`, a call's messages that `processor` just applied, left
/// unreached on `surface`. A call's own unreached component wins over
/// earlier ones, the first in the surface's order.
pub(super) fn orphans(processor: &MessageProcessor, surface: &str, messages: &[Value]) -> Orphans {
    let Some(shown) = processor.surface(surface) else {
        return Orphans::None;
    };
    let reached = reached(shown);
    let defined = defined(messages);
    let mut unreached = shown
        .components()
        .iter()
        .map(Component::id)
        .filter(|id| !reached.contains(id))
        .peekable();
    if unreached.peek().is_none() {
        return Orphans::None;
    }
    match unreached.find(|id| defined.contains(id)) {
        Some(own) => Orphans::Own(own.to_owned()),
        None => Orphans::Earlier,
    }
}

/// The messages that show `shown` again with only what its root reaches:
/// `deleteSurface`, then `createSurface` with its catalog, data model
/// setting and metadata, each reached component as the latest of `written`
/// wrote it, in the surface's order, and the data model as it stands.
/// `written` is every message that shaped the surface since it was last
/// created, oldest first. `None` when a reached component is in none of
/// them.
pub(super) fn recreated<'a>(
    shown: &Surface,
    written: impl IntoIterator<Item = &'a Value>,
) -> Option<Vec<Value>> {
    let wire = latest_wire(written);
    let reached = reached(shown);
    let components = shown
        .components()
        .iter()
        .filter(|component| reached.contains(component.id()))
        .map(|component| wire.get(component.id()).map(|wire| (*wire).clone()))
        .collect::<Option<Vec<Value>>>()?;
    let surface = shown.id();
    let mut create = Map::new();
    create.insert("surfaceId".to_owned(), Value::from(surface));
    if let Some(catalog) = shown.default_catalog() {
        create.insert("catalogId".to_owned(), Value::from(catalog));
    }
    if shown.sends_data_model() {
        create.insert("sendDataModel".to_owned(), Value::Bool(true));
    }
    if let Some(metadata) = shown.metadata() {
        create.insert("metadata".to_owned(), metadata.to_json());
    }
    create.insert("components".to_owned(), Value::Array(components));
    if let Some(Value::Object(data)) = shown.data().get(&Pointer::root()) {
        if !data.is_empty() {
            create.insert("dataModel".to_owned(), Value::Object(data.clone()));
        }
    }
    Some(vec![
        json!({ "version": PROTOCOL_VERSION, "deleteSurface": { "surfaceId": surface } }),
        json!({ "version": PROTOCOL_VERSION, "createSurface": create }),
    ])
}

/// Whether `messages` delete their surface, which leaves nothing that the
/// calls before them showed on it.
pub(super) fn deletes(messages: &[Value]) -> bool {
    messages
        .iter()
        .any(|message| message.get("deleteSurface").is_some())
}

/// The ids of the components `messages` define.
fn defined(messages: &[Value]) -> HashSet<&str> {
    messages
        .iter()
        .flat_map(components_of)
        .filter_map(|component| component.get("id")?.as_str())
        .collect()
}

/// Each component's wire form as the latest of `written` that defined it
/// wrote it.
fn latest_wire<'a>(written: impl IntoIterator<Item = &'a Value>) -> HashMap<&'a str, &'a Value> {
    written
        .into_iter()
        .flat_map(components_of)
        .filter_map(|component| Some((component.get("id")?.as_str()?, component)))
        .collect()
}

/// The components a `createSurface` or `updateComponents` message carries.
fn components_of(message: &Value) -> impl Iterator<Item = &Value> {
    ["createSurface", "updateComponents"]
        .into_iter()
        .filter_map(move |kind| message.get(kind)?.get("components")?.as_array())
        .flatten()
}

/// The ids of the components `shown`'s root reaches, the root included.
fn reached(shown: &Surface) -> HashSet<&str> {
    let by_id: HashMap<&str, &Component> = shown
        .components()
        .iter()
        .map(|component| (component.id(), component))
        .collect();
    let mut reached = HashSet::new();
    let mut pending = vec![ROOT];
    while let Some(id) = pending.pop() {
        let Some(component) = by_id.get(id) else {
            continue;
        };
        if reached.insert(component.id()) {
            for property in component.properties().values() {
                children(property, &mut pending);
            }
        }
    }
    reached
}

/// Queues the ids of the children `property` names.
fn children<'a>(property: &'a Property, pending: &mut Vec<&'a str>) {
    match property {
        Property::Child(id) => pending.push(id),
        Property::Children(ChildList::Ids(ids)) => {
            pending.extend(ids.iter().map(String::as_str));
        }
        Property::Children(ChildList::Template { component_id, .. }) => pending.push(component_id),
        Property::List(items) => items.iter().for_each(|item| children(item, pending)),
        Property::Object(members) => {
            members
                .values()
                .for_each(|member| children(member, pending));
        }
        Property::Value(_) | Property::Action(_) => {}
    }
}
