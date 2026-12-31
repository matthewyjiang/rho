//! Reconcile the reader's choices after a complete call or a reset replay.
//! The catalog graph includes closed content and inactive tabs; the drawing
//! tree does not. An incomplete walk cannot prove an item gone.

use rho_a2ui::{
    parse_template, resolve_path, Action, DataContext, Expr, Functions, MessageProcessor, Pointer,
    Resolved, ResolvedComponent, Scope, Surface,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use super::tree::{self, LocalState, Target};
use rho_sessions::tools::ui::surface_children;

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

/// Whether the event `action` sends from `scope` carries what is entered at
/// `path`: a binding in its context or its message is that place, a parent
/// of it, or a part of it, as `$/store/0` is of a choice.
pub(super) fn carries(action: &Action, scope: &Scope, path: &Pointer) -> bool {
    let Action::Event(event) = action else {
        return false;
    };
    let reads = |bound: &str| {
        Pointer::parse(&resolve_path(bound, Some(scope.path())))
            .is_ok_and(|bound| bound.is_prefix_of(path) || path.is_prefix_of(&bound))
    };
    let mut pending = vec![event.context.clone()];
    pending.extend(event.user_message.clone());
    while let Some(expr) = pending.pop() {
        match expr {
            Expr::Literal(_) => {}
            Expr::Path(bound) if reads(&bound) => return true,
            Expr::Path(_) => {}
            Expr::List(items) => pending.extend(items),
            Expr::Object(members) => pending.extend(members.into_values()),
            Expr::Call(call) => {
                if let ("formatString", Some(Expr::Literal(Value::String(template)))) =
                    (call.name.as_str(), call.args.get("value"))
                {
                    pending.extend(parse_template(template).unwrap_or_default());
                }
                pending.extend(call.args.into_values());
            }
        }
    }
    false
}

/// The outermost list owns the positions of nested template rows too.
pub(super) fn template_list<'a, 's>(
    surface: &'a Surface,
    scope: &'s Scope,
) -> Option<(&'s str, &'a Value)> {
    scope.index()?;
    let path = scope.path();
    path.match_indices('/').find_map(|(end, _)| {
        let parent = &path[..end];
        let value = surface.data().get(&Pointer::parse(parent).ok()?)?;
        value.is_array().then_some((parent, value))
    })
}

impl LocalState {
    pub(super) fn forget_list(&mut self, path: &str) {
        let kept = |target: &Target| {
            target.scope.index().is_none()
                || !target
                    .scope
                    .path()
                    .strip_prefix(path)
                    .is_some_and(|suffix| suffix.starts_with('/'))
        };
        self.sections.retain(|target, _| kept(target));
        self.selections.retain(|target, _| kept(target));
        self.searches.retain(|target, _| kept(target));
        self.touched.retain(|target, _| kept(target));
        self.answers
            .retain(|group, answer| kept(group) && kept(answer));
        self.carried
            .retain(|control, item| kept(control) && kept(item));
    }
}

/// Whether `value` is an answer, not an empty field, an empty box or a picker
/// without a choice.
fn is_entered(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(chosen) => !chosen.is_empty(),
        Value::Bool(true) | Value::Number(_) | Value::Object(_) => true,
    }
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
            if let Some((path, list)) = template_list(surface, &target.scope) {
                graph
                    .lists
                    .entry(path.to_owned())
                    .or_insert_with(|| list.clone());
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
            for (path, list) in &previous.lists {
                if self.lists.get(path) != Some(list) {
                    local.forget_list(path);
                }
            }
            local.answers.retain(|group, _| {
                if local.sections.contains_key(group) {
                    self.unchanged(group, &previous)
                } else {
                    previous.nodes == self.nodes
                }
            });
            local
                .carried
                .retain(|_, item| self.unchanged(item, &previous));
        }
        local
            .selections
            .retain(|target, _| self.nodes.contains_key(target));
        local.searches.retain(|target, search| {
            search.settle();
            self.nodes.contains_key(target)
        });
        local
            .touched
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

    /// The controls beside a title whose value the event of `action`, pressed
    /// in `scope`, brings to the session, each with its Collapsible. A control
    /// the user left empty is no answer, and isn't among them.
    pub(super) fn carried(
        &self,
        processor: &MessageProcessor,
        surface: &str,
        scope: &Scope,
        action: &Action,
    ) -> Vec<(Target, Target)> {
        let mut carried = Vec::new();
        let mut seen = HashSet::new();
        for (item, component) in &self.nodes {
            if component.kind != "Collapsible" {
                continue;
            }
            let mut pending = Vec::new();
            if let Some(actions) = component.properties.get("actions") {
                surface_children(actions, &mut pending);
            }
            while let Some((component, scope_of)) = pending.pop() {
                let target = Target {
                    component,
                    scope: scope_of,
                };
                if !seen.insert(target.clone()) {
                    continue;
                }
                let Some(node) = self.nodes.get(&target) else {
                    continue;
                };
                let value = node.properties.get("value").and_then(Resolved::value);
                if value.is_some_and(is_entered)
                    && tree::binding(processor, surface, &target, "value")
                        .is_some_and(|path| carries(action, scope, &path))
                {
                    carried.push((target, item.clone()));
                } else {
                    for value in node.properties.values() {
                        surface_children(value, &mut pending);
                    }
                }
            }
        }
        carried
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
