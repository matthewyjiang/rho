//! What a surface's root reaches, which is all that its clients draw.
//!
//! A2UI v1.0 has no message that removes a component: one that an update
//! leaves out of the tree stays in every processor, unseen.

use std::collections::{HashMap, HashSet};

use rho_a2ui::{ChildList, Component, Property, Surface};

/// The ids of the components the root of `surface` reaches, its own too.
pub(super) fn reached(surface: &Surface) -> HashSet<&str> {
    let by_id: HashMap<&str, &Component> = surface
        .components()
        .iter()
        .map(|component| (component.id(), component))
        .collect();
    let mut reached = HashSet::new();
    let mut pending = vec!["root"];
    while let Some(id) = pending.pop() {
        let Some(component) = by_id.get(id) else {
            continue;
        };
        if reached.insert(id) {
            for property in component.properties().values() {
                push_children(property, &mut pending);
            }
        }
    }
    reached
}

/// Adds the ids of the children `property` names.
fn push_children<'a>(property: &'a Property, children: &mut Vec<&'a str>) {
    match property {
        Property::Child(id) => children.push(id),
        Property::Children(ChildList::Ids(ids)) => {
            children.extend(ids.iter().map(String::as_str));
        }
        Property::Children(ChildList::Template { component_id, .. }) => children.push(component_id),
        Property::List(items) => items.iter().for_each(|item| push_children(item, children)),
        Property::Object(members) => members
            .values()
            .for_each(|member| push_children(member, children)),
        Property::Value(_) | Property::Action(_) => {}
    }
}
