//! Reconcile the reader's choices after a complete call or a reset replay.
//! The catalog graph includes closed content and inactive tabs; the drawing
//! tree does not. An incomplete walk cannot prove an item gone.

use rho_a2ui::{
    Action, DataContext, Expr, Functions, MessageProcessor, Resolved, ResolvedComponent, Scope,
    Surface,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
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

/// Template occurrences have positions, not stable IDs.
pub(super) fn list_path(scope: &Scope) -> Option<&str> {
    scope.index()?;
    Some(scope.path().rsplit_once('/')?.0)
}

#[derive(Default)]
pub(super) struct Snapshot {
    nodes: HashMap<Target, ResolvedComponent>,
    lists: HashMap<String, Value>,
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
            if let Some(path) = list_path(&target.scope) {
                if !graph.lists.contains_key(path) {
                    let pointer = rho_a2ui::Pointer::parse(path).ok()?;
                    graph
                        .lists
                        .insert(path.to_owned(), surface.data().get(&pointer)?.clone());
                }
            }
            for value in node.properties.values_mut() {
                surface_children(value, &mut pending);
                if let Resolved::Action(action) = value {
                    if let (Some(context), Action::Event(event)) =
                        (payload(surface, &target.scope, action), action)
                    {
                        event.context = Expr::Literal(context);
                    }
                }
            }
            graph.nodes.insert(target, node);
        }
        Some(graph)
    }

    pub(super) fn reconcile(self, before: Option<Self>, local: &mut LocalState) {
        if let Some(previous) = before {
            let kept = |target: &Target| {
                list_path(&target.scope)
                    .is_none_or(|path| previous.lists.get(path) == self.lists.get(path))
            };
            local.sections.retain(|target, _| kept(target));
            local.selections.retain(|target, _| kept(target));
            local.answers.retain(|group, answer| {
                if !kept(group) || !kept(answer) {
                    return false;
                }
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
}
