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
    Action, Change, Dispatched, Interaction, MessageProcessor, Pointer, Processed, Scope, Surface,
    UserActivation, Validation,
};
use rho_sdk::ToolCallId;
use serde_json::Value;

use super::{
    inner::{self, Kept, Layout},
    list::List,
    reconcile::{self, Snapshot},
    tree::{self, Control, LocalState, Reach, SurfaceTree, Target},
    StandsFor,
};
use crate::tools::ui::surface_processor;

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
    replay: HashMap<String, Replayed>,
    /// The surfaces that may show a list not read yet.
    unsettled: BTreeSet<String>,
}

/// What the reader chose on a surface before it was replayed.
struct Replayed {
    local: LocalState,
    snapshot: Option<Snapshot>,
    inner: Vec<Kept>,
}

impl Default for SurfaceStore {
    fn default() -> Self {
        Self {
            processor: surface_processor(Validation::Skip),
            applied: BTreeSet::new(),
            shown: Vec::new(),
            local: HashMap::new(),
            replay: HashMap::new(),
            unsettled: BTreeSet::new(),
        }
    }
}

impl SurfaceStore {
    pub(super) fn begin_replay(&mut self) {
        let mut previous = std::mem::take(self);
        self.replay = previous
            .local
            .drain()
            .filter_map(|(id, mut local)| {
                if local.sections.is_empty() && local.answers.is_empty() && local.lists.is_empty() {
                    return None;
                }
                let surface = previous.processor.surface(&id)?;
                let replayed = Replayed {
                    inner: inner::take(surface, &mut local),
                    snapshot: Snapshot::read(&previous.processor, &id),
                    local,
                };
                Some((id, replayed))
            })
            .collect();
    }

    pub(super) fn finish_replay(&mut self) -> bool {
        let mut restored = false;
        for (id, replayed) in self.replay.drain() {
            let (Some(local), Some(surface)) =
                (self.local.get_mut(&id), self.processor.surface(&id))
            else {
                continue;
            };
            *local = replayed.local;
            if let Some(after) = Snapshot::read(&self.processor, &id) {
                after.reconcile(replayed.snapshot, local);
            }
            update_lists(surface, local, None);
            inner::put_back(replayed.inner, surface, local, Layout::Same);
            self.unsettled.insert(id);
            restored = true;
        }
        restored
    }

    /// Applies the `messages` call `call` carries about `surface`, unless
    /// it has them already, and says whether it applied them.
    pub(super) fn apply(&mut self, call: &ToolCallId, surface: &str, messages: &[Value]) -> bool {
        if !self.applied.insert(call.clone()) {
            return false;
        }
        let inner = match (self.processor.surface(surface), self.local.get_mut(surface)) {
            (Some(shown), Some(local)) => inner::take(shown, local),
            (None, _) | (_, None) => Vec::new(),
        };
        let before = self
            .local
            .get(surface)
            .filter(|local| {
                !local.answers.is_empty()
                    || local.sections.keys().any(|t| t.scope.index().is_some())
                    || local.selections.keys().any(|t| t.scope.index().is_some())
                    || local.lists.keys().any(|t| t.scope.index().is_some())
            })
            .and_then(|_| Snapshot::read(&self.processor, surface));
        let processed = self.processor.process(&Value::Array(messages.to_vec()));
        for error in processed.errors() {
            tracing::debug!(surface, error = error.message(), "a2ui message refused");
        }
        // Reconcile only after the complete call, including delete + create.
        if let Some(shown) = self.processor.surface(surface) {
            let local = self.local.entry(surface.to_owned()).or_default();
            if let Some(after) = Snapshot::read(&self.processor, surface) {
                after.reconcile(before, local);
            }
            let (written, layout) = changes(&processed);
            update_lists(shown, local, written.as_deref());
            inner::put_back(inner, shown, local, layout);
            self.unsettled.insert(surface.to_owned());
        } else {
            self.local.remove(surface);
        }
        self.shown.retain(|(shown, _)| shown != surface);
        self.shown.push((surface.to_owned(), call.clone()));
        true
    }

    /// The data that `control` of `surface` stands for.
    pub(super) fn stands_for(&self, surface: &str, control: &tree::Focusable) -> StandsFor {
        let (Some(shown), Some(local)) = (self.processor.surface(surface), self.local.get(surface))
        else {
            return StandsFor::default();
        };
        let scope = &control.target.scope;
        let context = match &control.control {
            Control::Button(tree::Button::Ready { action, .. })
            | Control::Answer {
                action: Some(action),
                ..
            } => reconcile::payload(shown, scope, action),
            _ => None,
        };
        let list = match (&control.control, &control.reach) {
            // A list acts on nothing by itself, and an answer names its item.
            (Control::List | Control::Answer { .. }, _) => None,
            // Only its own item: the list may change around it.
            (_, Reach::Inside(list)) => local
                .lists
                .get(list)
                .and_then(|list| inner::item(shown, list.items(), scope)),
            (_, Reach::Always | Reach::Never) => {
                reconcile::template_list(shown, scope).map(|(_, list)| list)
            }
        };
        StandsFor {
            list: list.cloned(),
            context,
        }
    }

    /// Reads the lists that surfaces show since they changed.
    pub(super) fn settle(&mut self) {
        for id in std::mem::take(&mut self.unsettled) {
            let (Some(surface), Some(local)) =
                (self.processor.surface(&id), self.local.get_mut(&id))
            else {
                continue;
            };
            let missing = tree::build(&self.processor, &id, local).map(|built| built.missing);
            for target in missing.into_iter().flatten() {
                if let Some(list) = List::read(surface, &target.component, &target.scope) {
                    local.lists.insert(target, list);
                }
            }
        }
    }

    /// Says which list of which surface the keyboard is in, if any. Returns
    /// whether that moved a row.
    pub(super) fn hold(&mut self, held: Option<(&str, &Target)>) -> bool {
        let mut changed = false;
        for (surface, local) in &mut self.local {
            for (target, list) in &mut local.lists {
                changed |= list.hold(held == Some((surface, target)));
            }
        }
        changed
    }

    pub(super) fn list_mut(&mut self, surface: &str, target: &Target) -> Option<&mut List> {
        self.local.get_mut(surface)?.lists.get_mut(target)
    }

    pub(super) fn open_section(&mut self, surface: &str, target: &Target, open: bool) {
        if let Some(local) = self.local.get_mut(surface) {
            local.sections.insert(target.clone(), open);
            self.unsettled.insert(surface.to_owned());
        }
    }

    pub(super) fn clear_answers(&mut self) -> bool {
        let mut changed = false;
        for local in self.local.values_mut() {
            changed |= !local.answers.is_empty();
            local.answers.clear();
            for list in local.lists.values_mut() {
                changed |= list.clear_answers();
            }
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
        tree::build(&self.processor, surface, local).map(|built| built.tree)
    }

    /// The control at `index` of those the keyboard reaches on `surface`.
    pub(super) fn control(&self, surface: &str, index: usize) -> Option<tree::Focusable> {
        self.tree(surface)?.focusables.into_iter().nth(index)
    }

    /// The value at `binding` in `surface`'s data model.
    pub(super) fn read(&self, surface: &str, binding: &Pointer) -> Option<&Value> {
        self.processor.surface(surface)?.data().get(binding)
    }

    /// Writes what the user entered at `binding`, as a two-way binding
    /// does.
    pub(super) fn write(&mut self, surface: &str, binding: &Pointer, value: Value) {
        let Some(shown) = self.processor.surface_mut(surface) else {
            return;
        };
        let mut local = self.local.get_mut(surface);
        let inner = local
            .as_deref_mut()
            .map(|local| inner::take(shown, local))
            .unwrap_or_default();
        let previous = shown.data().get(binding);
        let list_changed =
            (value.is_array() || previous.is_some_and(Value::is_array)) && previous != Some(&value);
        let written = shown.set_data(binding, value);
        if let Err(error) = &written {
            tracing::debug!(%error, "a surface's data model refused a write");
        }
        if let Some(local) = local {
            if written.is_ok() && list_changed {
                local.forget_list(&binding.to_string());
            }
            update_lists(shown, local, Some(std::slice::from_ref(binding)));
            inner::put_back(inner, shown, local, Layout::Same);
            self.unsettled.insert(surface.to_owned());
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
        self.unsettled.insert(surface.to_owned());
    }

    /// Runs `action` of component `source`, which the user just activated.
    pub(super) fn dispatch(
        &mut self,
        surface: &str,
        source: &str,
        scope: &Scope,
        action: &Action,
    ) -> Option<Dispatched> {
        self.processor.dispatch_action(
            &Interaction {
                surface_id: surface,
                source_component_id: source,
                scope: scope.clone(),
                activation: UserActivation::Present,
                metadata: None,
                at: SystemTime::now(),
            },
            action,
        )
    }
}

/// Brings the lists of a surface up to date, and forgets those it no longer
/// has.
fn update_lists(surface: &Surface, local: &mut LocalState, written: Option<&[Pointer]>) {
    local.lists.retain(|target, list| {
        // The place of a list inside a template may now be another item's.
        let written = written.filter(|_| target.scope.index().is_none());
        list.update(surface, &target.component, &target.scope, written)
    });
}

/// Where the data was written, or `None` for all of it, and whether any
/// component changed.
fn changes(processed: &Processed) -> (Option<Vec<Pointer>>, Layout) {
    let mut written = Some(Vec::new());
    let mut layout = Layout::Same;
    for change in &processed.changes {
        match change {
            Change::DataUpdated { path, .. } => {
                if let Some(written) = &mut written {
                    written.push(path.clone());
                }
            }
            Change::SurfaceCreated { .. } | Change::SurfaceDeleted { .. } => {
                written = None;
                layout = Layout::Changed;
            }
            Change::ComponentAdded { .. }
            | Change::ComponentUpdated { .. }
            | Change::ComponentRemoved { .. } => layout = Layout::Changed,
        }
    }
    (written, layout)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
