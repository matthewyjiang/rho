//! What a surface's root reaches, which is all that its clients draw.
//!
//! A2UI v1.0 has no message that removes a component, so an update removes
//! one by leaving it out of the tree. It stays in every processor, unseen,
//! and a later update can put it back by naming it.

use std::collections::{BTreeMap, HashMap, HashSet};

use rho_a2ui::{ChildList, Component, Property, Surface};
use serde_json::Value;

/// The components a surface's root reaches, by id, each with its children's
/// ids.
#[derive(Default)]
pub(super) struct Reached(BTreeMap<String, Vec<String>>);

impl Reached {
    /// What the root of `surface` reaches: nothing without a surface.
    pub(super) fn on(surface: Option<&Surface>) -> Self {
        let by_id: HashMap<&str, &Component> = surface
            .into_iter()
            .flat_map(Surface::components)
            .map(|component| (component.id(), component))
            .collect();
        let mut reached = BTreeMap::new();
        let mut pending = vec!["root".to_owned()];
        while let Some(id) = pending.pop() {
            let Some(component) = by_id.get(id.as_str()) else {
                continue;
            };
            if reached.contains_key(&id) {
                continue;
            }
            let mut children = Vec::new();
            for property in component.properties().values() {
                push_children(property, &mut children);
            }
            pending.extend(children.iter().cloned());
            reached.insert(id, children);
        }
        Self(reached)
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    /// What `self` has and `after`, the same surface later, lacks: the top
    /// of each part that went, without what was inside it. A surface that
    /// was deleted lost no part.
    pub(super) fn removed(&self, after: &Self) -> Vec<String> {
        if after.0.is_empty() {
            return Vec::new();
        }
        let gone = || self.0.iter().filter(|(id, _)| !after.contains(id));
        let inside: HashSet<&String> = gone().flat_map(|(_, children)| children).collect();
        gone()
            .map(|(id, _)| id)
            .filter(|id| !inside.contains(id))
            .cloned()
            .collect()
    }
}

/// Adds the ids of the children `property` names.
fn push_children(property: &Property, children: &mut Vec<String>) {
    match property {
        Property::Child(id) => children.push(id.clone()),
        Property::Children(ChildList::Ids(ids)) => children.extend(ids.iter().cloned()),
        Property::Children(ChildList::Template { component_id, .. }) => {
            children.push(component_id.clone());
        }
        Property::List(items) => items.iter().for_each(|item| push_children(item, children)),
        Property::Object(members) => members
            .values()
            .for_each(|member| push_children(member, children)),
        Property::Value(_) | Property::Action(_) => {}
    }
}

/// The ids of the components `messages` define, in order, but for those of a
/// surface that a later one of them deletes.
pub(super) fn defined(messages: &[Value]) -> impl Iterator<Item = &str> {
    messages
        .rsplit(|message| message.get("deleteSurface").is_some())
        .next()
        .into_iter()
        .flatten()
        .flat_map(|message| {
            ["createSurface", "updateComponents"]
                .into_iter()
                .filter_map(|kind| message.get(kind)?.get("components")?.as_array())
        })
        .flatten()
        .filter_map(|component| component.get("id")?.as_str())
}
