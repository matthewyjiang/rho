//! What a surface's root reaches, which is all that its clients draw.
//!
//! A2UI v1.0 has no message that removes a component: one that an update
//! leaves out of the tree stays in every processor, unseen. It is gone all
//! the same: a client that came later never got it, so an update that wants
//! it back has to define it again.

use std::collections::{HashMap, HashSet};

use rho_a2ui::{ChildList, Component, Property, Surface};
use serde_json::Value;

/// A surface's components by id, to follow what they are made of.
pub(crate) struct Components<'a>(HashMap<&'a str, &'a Component>);

impl<'a> Components<'a> {
    pub(crate) fn of(surface: &'a Surface) -> Self {
        let components = surface.components().iter();
        Self(
            components
                .map(|component| (component.id(), component))
                .collect(),
        )
    }

    /// The catalog name of the component `id`.
    pub(crate) fn kind(&self, id: &str) -> Option<&'a str> {
        self.0.get(id).map(|component| component.kind())
    }

    /// The ids of the components `from` reach, their own too.
    pub(crate) fn reached<'s>(&self, from: impl IntoIterator<Item = &'s str>) -> HashSet<&'a str>
    where
        'a: 's,
    {
        let mut reached = HashSet::new();
        let mut pending: Vec<&'s str> = from.into_iter().collect();
        while let Some(id) = pending.pop() {
            let Some(component) = self.0.get(id) else {
                continue;
            };
            if reached.insert(component.id()) {
                for property in component.properties().values() {
                    push_children(property, &mut pending);
                }
            }
        }
        reached
    }
}

/// The ids of the components the root of `surface` reaches, its own too.
pub(super) fn reached(surface: &Surface) -> HashSet<&str> {
    Components::of(surface).reached(["root"])
}

/// What a call took off a surface that was as `before` and is as `after`: the
/// top of each part that went, without what was inside it, in the surface's
/// order. A surface that was made or deleted lost no part.
pub(super) fn removed(before: Option<&Surface>, after: Option<&Surface>) -> Vec<String> {
    let (Some(before), Some(after)) = (before, after) else {
        return Vec::new();
    };
    let (had, has) = (reached(before), reached(after));
    let gone = || {
        let components = before.components().iter();
        components.filter(|component| had.contains(component.id()) && !has.contains(component.id()))
    };
    let mut inside = Vec::new();
    for property in gone().flat_map(|component| component.properties().values()) {
        push_children(property, &mut inside);
    }
    gone()
        .map(Component::id)
        .filter(|id| !inside.contains(id))
        .map(str::to_owned)
        .collect()
}

/// Why the call that sent `messages` may not leave the surface that was as
/// `before` as `after`: it defines a component that the root does not reach,
/// or the root reaches one again that it does not define.
pub(super) fn misplaced(
    before: Option<&Surface>,
    after: &Surface,
    messages: &[Value],
) -> Option<String> {
    let had = before.map(reached).unwrap_or_default();
    let has = reached(after);
    let defined: HashSet<_> = definitions(messages)
        .filter_map(|component| component.get("id")?.as_str())
        .collect();
    after.components().iter().map(Component::id).find_map(|id| {
        match (defined.contains(id), has.contains(id)) {
            (true, false) => Some(format!("Component '{id}' is not reachable from 'root'")),
            (false, true) if !had.contains(id) => Some(format!(
                "Dangling reference to non-existent component '{id}': an earlier update removed \
                 it, so define it again"
            )),
            _ => None,
        }
    })
}

/// The components `messages` define.
pub(super) fn definitions(messages: &[Value]) -> impl Iterator<Item = &Value> {
    messages
        .iter()
        .flat_map(|message| {
            ["createSurface", "updateComponents"]
                .into_iter()
                .filter_map(|kind| message.get(kind)?.get("components")?.as_array())
        })
        .flatten()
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
