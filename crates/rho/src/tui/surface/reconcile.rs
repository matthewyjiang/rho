//! Reconcile the reader's choices after a complete call or a reset replay.
//! The catalog graph includes closed content and inactive tabs; the drawing
//! tree does not. An incomplete walk cannot prove an item gone.

use rho_a2ui::{
    Action, DataContext, Expr, Functions, MessageProcessor, Resolved, ResolvedComponent, Scope,
    Surface,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::LazyLock,
};

use super::tree::{self, LocalState, Target};
use crate::tools::ui::surface_children;

/// Both dynamic parts of an event, evaluated without dispatching it.
pub(super) fn payload(surface: &Surface, scope: &Scope, action: &Action) -> Option<Value> {
    static FUNCTIONS: LazyLock<Functions> = LazyLock::new(Functions::basic);
    let Action::Event(event) = action else {
        return None;
    };
    let mut context = DataContext::new(surface.data(), &FUNCTIONS).with_scope(scope.path());
    if let Some(index) = scope.index() {
        context = context.with_index(index);
    }
    let args = context.evaluate(&event.context).ok()?;
    let message = event
        .user_message
        .as_ref()
        .map(|expr| context.evaluate(expr))
        .transpose()
        .ok()?;
    Some(serde_json::json!([args, message]))
}

/// Only the properties the row uses distinguish it from its siblings.
type Item = BTreeMap<(String, String), Value>;

#[derive(Default)]
pub(super) struct Snapshot {
    nodes: HashMap<Target, ResolvedComponent>,
    items: HashMap<Scope, Item>,
}

impl Snapshot {
    pub(super) fn read(processor: &MessageProcessor, id: &str) -> Option<Self> {
        let surface = processor.surface(id)?;
        let mut graph = Self::default();
        let mut pending = vec![("root".to_owned(), Scope::root())];
        while let Some((component, scope)) = pending.pop() {
            if graph.nodes.len() == tree::MAX_NODES {
                return None;
            }
            let target = Target { component, scope };
            if graph.nodes.contains_key(&target) {
                continue;
            }
            let mut node = processor.resolve(id, &target.component, &target.scope)?;
            for (name, value) in &mut node.properties {
                surface_children(value, &mut pending);
                if let Resolved::Action(action) = value {
                    if let (Some(context), Action::Event(event)) =
                        (payload(surface, &target.scope, action), action)
                    {
                        event.context = Expr::Literal(context);
                    }
                }
                if target.scope.index().is_some() {
                    let observed = match value {
                        Resolved::Value(value) => value.clone(),
                        Resolved::Action(Action::Event(event)) => {
                            let Expr::Literal(context) = &event.context else {
                                continue;
                            };
                            serde_json::json!([event.name, context])
                        }
                        _ => continue,
                    };
                    graph
                        .items
                        .entry(target.scope.clone())
                        .or_default()
                        .insert((target.component.clone(), name.clone()), observed);
                }
            }
            graph.nodes.insert(target, node);
        }
        Some(graph)
    }

    pub(super) fn reconcile(self, before: Option<Self>, local: &mut LocalState) {
        if let Some(mut previous) = before {
            previous.follow_items(&self, local);
            local.answers.retain(|group, _| {
                if local.sections.contains_key(group) {
                    self.unchanged(group, &previous)
                } else {
                    previous.nodes == self.nodes
                }
            });
        }
        local
            .selections
            .retain(|target, _| self.nodes.contains_key(target));
        local.sections.retain(|target, _| {
            self.nodes
                .get(target)
                .is_some_and(|c| c.kind == "Collapsible")
        });
        for (target, component) in self.nodes {
            if component.kind == "Collapsible" {
                local.sections.entry(target).or_insert_with(|| {
                    component
                        .properties
                        .get("open")
                        .and_then(Resolved::boolean)
                        .unwrap_or(false)
                });
            }
        }
    }

    fn unchanged(&self, group: &Target, before: &Self) -> bool {
        let mut pending = vec![(group.component.clone(), group.scope.clone())];
        let mut seen = HashSet::new();
        while let Some((component, scope)) = pending.pop() {
            let target = Target { component, scope };
            let Some(current) = self.nodes.get(&target) else {
                return false;
            };
            if before.nodes.get(&target) != Some(current) {
                return false;
            }
            if seen.insert(target) {
                for value in current.properties.values() {
                    surface_children(value, &mut pending);
                }
            }
        }
        true
    }

    /// Scopes are array positions. Move state with an unambiguous unchanged
    /// item, never onto its replacement. An in-place data edit alone is not
    /// a reason to reset reader choices or unlock an unchanged section.
    fn follow_items(&mut self, after: &Self, local: &mut LocalState) {
        if self.items == after.items {
            return;
        }
        let old = positions(&self.items);
        let new = positions(&after.items);
        let mut moves = HashMap::new();
        for (scope, value) in &self.items {
            let list = list_path(scope);
            let current = after.items.get(scope);
            if current == Some(value) {
                continue;
            }
            if let Some(Some(next)) = new
                .get(&(list, value))
                .filter(|_| old[&(list, value)].is_some())
            {
                moves.insert(scope.clone(), Some((*next).clone()));
            } else if current.is_none_or(|item| old.contains_key(&(list, item))) {
                moves.insert(scope.clone(), None);
            }
        }
        if moves.is_empty() {
            return;
        }
        let relocate = |mut target: Target| {
            if let Some(scope) = moves.get(&target.scope) {
                target.scope = scope.clone()?;
            }
            Some(target)
        };
        local.sections = local
            .sections
            .drain()
            .filter_map(|(t, v)| Some((relocate(t)?, v)))
            .collect();
        local.selections = local
            .selections
            .drain()
            .filter_map(|(t, v)| Some((relocate(t)?, v)))
            .collect();
        local.answers = local
            .answers
            .drain()
            .filter_map(|(t, v)| Some((relocate(t)?, relocate(v)?)))
            .collect();
        self.nodes = self
            .nodes
            .drain()
            .filter_map(|(target, mut node)| {
                let target = relocate(target)?;
                for property in node.properties.values_mut() {
                    move_children(property, &moves);
                }
                Some((target, node))
            })
            .collect();
    }
}

fn list_path(scope: &Scope) -> &str {
    scope.path().rsplit_once('/').map_or("", |(list, _)| list)
}

fn positions(items: &HashMap<Scope, Item>) -> HashMap<(&str, &Item), Option<&Scope>> {
    let mut positions = HashMap::new();
    for (scope, item) in items {
        positions
            .entry((list_path(scope), item))
            .and_modify(|position| *position = None)
            .or_insert(Some(scope));
    }
    positions
}

fn move_children(property: &mut Resolved, moves: &HashMap<Scope, Option<Scope>>) {
    let adjust = |child: &mut rho_a2ui::ChildRef| {
        if let Some(Some(scope)) = moves.get(&child.scope) {
            child.scope = scope.clone();
        }
    };
    match property {
        Resolved::Child(child) => adjust(child),
        Resolved::Children(children) => children.iter_mut().for_each(adjust),
        Resolved::List(items) => items.iter_mut().for_each(|item| move_children(item, moves)),
        Resolved::Object(items) => items
            .values_mut()
            .for_each(|item| move_children(item, moves)),
        Resolved::Value(_) | Resolved::Action(_) => {}
    }
}
