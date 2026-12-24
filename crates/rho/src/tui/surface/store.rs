//! The followed session's A2UI processor, and which call each surface is
//! drawn under.
//!
//! The daemon checked every message before sending it, and resends a
//! call's surface with each update of the call, so the store applies a
//! call's messages once and trusts them. Nothing here outlasts a reset:
//! the replay shows every call again, in order.

use std::{
    collections::{BTreeSet, HashMap},
    time::SystemTime,
};

use rho_a2ui::{
    Action, Catalog, Dispatched, Functions, Interaction, MessageProcessor, Pointer,
    ResolvedComponent, Scope, UserActivation, Validation,
};
use rho_sdk::ToolCallId;
use serde_json::Value;

use super::tree::{self, LocalState, SurfaceTree, Target};
use crate::tools::ui::surface_children;

type Reachable = HashMap<Target, ResolvedComponent>;

pub(super) struct SurfaceStore {
    processor: MessageProcessor,
    /// The calls whose messages the processor has.
    applied: BTreeSet<ToolCallId>,
    /// Each surface a call showed and the latest call that showed it, the
    /// one whose card it is drawn under; most recently shown last.
    shown: Vec<(String, ToolCallId)>,
    /// What the user chose on each surface that its data model does not
    /// hold.
    local: HashMap<String, LocalState>,
    /// A same-session replay rebuilds the graph one call at a time. Only
    /// the final graph says which of the reader's sections survived.
    replay: HashMap<String, HashMap<Target, bool>>,
}

impl Default for SurfaceStore {
    fn default() -> Self {
        let mut processor = MessageProcessor::new(Validation::Skip);
        processor
            .add_catalog(Catalog::basic().clone(), Functions::basic())
            .expect("the basic catalog compiles");
        processor
            .add_catalog(Catalog::rho().clone(), Functions::new())
            .expect("the Rho catalog compiles");
        Self {
            processor,
            applied: BTreeSet::new(),
            shown: Vec::new(),
            local: HashMap::new(),
            replay: HashMap::new(),
        }
    }
}

impl SurfaceStore {
    pub(super) fn begin_replay(&mut self) {
        let previous = std::mem::take(self);
        self.replay = previous.local.into_iter().filter_map(|(id, state)| {
            (!state.sections.is_empty()).then_some((id, state.sections))
        }).collect();
    }

    pub(super) fn finish_replay(&mut self) -> bool {
        let mut changed = false;
        for (id, sections) in self.replay.drain() {
            if let Some(local) = self.local.get_mut(&id) {
                for (target, open) in sections {
                    if let Some(current) = local.sections.get_mut(&target) {
                        changed |= *current != open;
                        *current = open;
                    }
                }
            }
        }
        changed
    }

    /// Applies the `messages` call `call` carries about `surface`, unless
    /// it has them already, and says whether it applied them.
    pub(super) fn apply(&mut self, call: &ToolCallId, surface: &str, messages: &[Value]) -> bool {
        if !self.applied.insert(call.clone()) {
            return false;
        }
        let mut items = HashMap::new();
        if let Some(local) = self.local.get(surface) {
            for target in local.sections.keys().chain(local.selections.keys()) {
                if target.scope.index().is_some() {
                    items.entry(target.scope.clone()).or_insert_with(|| self.item(surface, &target.scope).cloned());
                }
            }
        }
        let before = self
            .local
            .get(surface)
            .filter(|local| !local.answers.is_empty())
            .and_then(|_| self.reachable(surface));
        let processed = self.processor.process(&Value::Array(messages.to_vec()));
        for error in processed.errors() {
            tracing::debug!(surface, error = error.message(), "a2ui message refused");
        }
        items.retain(|scope, item| self.item(surface, scope) != item.as_ref());
        if let Some(local) = self.local.get_mut(surface) {
            local.sections.retain(|target, _| !items.contains_key(&target.scope));
            local.selections.retain(|target, _| !items.contains_key(&target.scope));
            local.answers.retain(|target, _| !items.contains_key(&target.scope));
        }
        self.update_local(surface, before.as_ref());
        self.shown.retain(|(shown, _)| shown != surface);
        self.shown.push((surface.to_owned(), call.clone()));
        true
    }

    /// Reconcile after the whole call: a rewrite may delete and recreate
    /// the surface without removing the section the reader opened.
    fn update_local(&mut self, surface: &str, before: Option<&Reachable>) {
        if self.processor.surface(surface).is_none() {
            self.local.remove(surface);
            return;
        }
        let after = self.reachable(surface);
        let local = self.local.entry(surface.to_owned()).or_default();
        // An incomplete walk cannot prove a component gone or its answer
        // obsolete. Keep those choices until a complete walk or turn end.
        let Some(after) = after else { return };
        if let Some(before) = before {
            local.answers.retain(|group, _| {
                if local.sections.contains_key(group) {
                    unchanged(group, before, &after)
                } else {
                    before == &after
                }
            });
        }
        local
            .selections
            .retain(|target, _| after.contains_key(target));
        local
            .sections
            .retain(|target, _| after.get(target).is_some_and(|c| c.kind == "Collapsible"));
        for (target, component) in after {
            if component.kind == "Collapsible" {
                local.sections.entry(target).or_insert_with(|| {
                    component
                        .properties
                        .get("open")
                        .and_then(rho_a2ui::Resolved::boolean)
                        .unwrap_or(false)
                });
            }
        }
    }

    /// The catalog walk includes closed content and inactive tabs, unlike
    /// the keyboard tree, and excludes old components no longer under root.
    fn reachable(&self, surface: &str) -> Option<Reachable> {
        let mut pending = vec![("root".to_owned(), Scope::root())];
        let mut reached = Reachable::new();
        while let Some((component, scope)) = pending.pop() {
            if reached.len() == tree::MAX_NODES {
                return None;
            }
            let target = Target { component, scope };
            if reached.contains_key(&target) {
                continue;
            }
            if let Some(resolved) =
                self.processor
                    .resolve(surface, &target.component, &target.scope)
            {
                for value in resolved.properties.values() {
                    surface_children(value, &mut pending);
                }
                reached.insert(target, resolved);
            }
        }
        Some(reached)
    }

    pub(super) fn item(&self, surface: &str, scope: &Scope) -> Option<&Value> {
        scope.index()?;
        self.read(surface, &Pointer::parse(scope.path()).ok()?)
    }

    pub(super) fn open_section(&mut self, surface: &str, target: &Target, open: bool) {
        if let Some(local) = self.local.get_mut(surface) {
            local.sections.insert(target.clone(), open);
        }
    }

    pub(super) fn clear_answers(&mut self) -> bool {
        let mut changed = false;
        for local in self.local.values_mut() {
            changed |= !local.answers.is_empty();
            local.answers.clear();
        }
        changed
    }

    pub(super) fn answered(&mut self, surface: &str, group: Target, button: Target) {
        self.local
            .entry(surface.to_owned())
            .or_default()
            .answers
            .insert(group, button);
    }

    /// The call whose card `surface` is drawn under, while it exists.
    pub(super) fn drawn_under(&self, surface: &str) -> Option<&ToolCallId> {
        self.processor.surface(surface)?;
        self.shown
            .iter()
            .find_map(|(shown, call)| (shown == surface).then_some(call))
    }

    /// The surfaces that exist, the one shown last first.
    pub(super) fn latest_first(&self) -> impl Iterator<Item = &str> {
        self.shown
            .iter()
            .rev()
            .map(|(surface, _)| surface.as_str())
            .filter(|surface| self.processor.surface(surface).is_some())
    }

    pub(super) fn tree(&self, surface: &str) -> Option<SurfaceTree> {
        let local = self.local.get(surface)?;
        tree::build(&self.processor, surface, local)
    }

    /// The value at `binding` in `surface`'s data model.
    pub(super) fn read(&self, surface: &str, binding: &Pointer) -> Option<&Value> {
        self.processor.surface(surface)?.data().get(binding)
    }

    /// Writes what the user entered at `binding`, as a two-way binding
    /// does.
    pub(super) fn write(&mut self, surface: &str, binding: &Pointer, value: Value) {
        let Some(surface) = self.processor.surface_mut(surface) else {
            return;
        };
        if let Err(error) = surface.set_data(binding, value) {
            tracing::debug!(%error, "a surface's data model refused a write");
        }
    }

    /// What the user chose on `target` that the data model does not hold:
    /// its tab, or whether its modal is open.
    pub(super) fn local(&self, surface: &str, target: &Target) -> usize {
        self.local
            .get(surface)
            .and_then(|local| local.selections.get(target))
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn set_local(&mut self, surface: &str, target: &Target, value: usize) {
        self.local
            .entry(surface.to_owned())
            .or_default()
            .selections
            .insert(target.clone(), value);
    }

    /// Runs `action` of `target`, which the user just activated.
    pub(super) fn dispatch(
        &mut self,
        surface: &str,
        target: &Target,
        action: &Action,
    ) -> Option<Dispatched> {
        self.processor.dispatch_action(
            &Interaction {
                surface_id: surface,
                source_component_id: &target.component,
                scope: target.scope.clone(),
                activation: UserActivation::Present,
                metadata: None,
                at: SystemTime::now(),
            },
            action,
        )
    }
}

fn unchanged(group: &Target, before: &Reachable, after: &Reachable) -> bool {
    let mut pending = vec![(group.component.clone(), group.scope.clone())];
    let mut seen = std::collections::HashSet::new();
    while let Some((component, scope)) = pending.pop() {
        let target = Target { component, scope };
        let Some(current) = after.get(&target) else {
            return false;
        };
        if before.get(&target) != Some(current) {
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

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
