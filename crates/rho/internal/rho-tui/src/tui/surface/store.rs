//! The followed session's A2UI processor, and which call each surface is
//! drawn under.
//!
//! The daemon checked every message before sending it, and resends a
//! call's surface with each update of the call, so the store applies a
//! call's messages once and trusts them. A reset starts it over, since the
//! replay shows every call again, in order. What the reader chose and what
//! they entered go back once the replay is over.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    time::SystemTime,
};

use rho_a2ui::{
    Action, Change, Dispatched, Interaction, MessageProcessor, Pointer, Scope, UserActivation,
    Validation,
};
use rho_sdk::ToolCallId;
use serde_json::Value;

use super::reconcile::{self, Snapshot};
use super::search::RowTexts;
use super::tree::{self, LocalState, SurfaceTree, Target};
use super::unsent::{TooLarge, Unsent};
use super::StandsFor;
use rho_sessions::{
    drafts::{InputChanges, InputPlace, SurfaceInput},
    tools::ui::surface_processor,
};

pub(super) struct SurfaceStore {
    pub(super) processor: MessageProcessor,
    /// What the rows of searched lists say, until `processor` changes.
    pub(super) row_texts: RefCell<RowTexts>,
    /// The same calls without what the user entered: what the agent wrote.
    agent: MessageProcessor,
    unsent: Unsent,
    /// Whether a reset's replay is under way: until its end the surfaces are
    /// older ones, which say nothing about what was entered.
    replaying: bool,
    /// The calls whose messages the processor has.
    applied: BTreeSet<ToolCallId>,
    /// Each surface a call showed and the latest call that showed it, the
    /// one whose card it is drawn under; most recently shown last.
    shown: Vec<(String, ToolCallId)>,
    /// What the user chose on each surface that its data model does not
    /// hold.
    pub(super) local: HashMap<String, LocalState>,
    /// A same-session replay rebuilds the graph one call at a time. Only
    /// the final graph says which of the reader's sections survived.
    replay: HashMap<String, (LocalState, Option<Snapshot>)>,
}

impl Default for SurfaceStore {
    fn default() -> Self {
        Self {
            processor: surface_processor(Validation::Skip),
            row_texts: RefCell::default(),
            agent: surface_processor(Validation::Skip),
            unsent: Unsent::default(),
            replaying: false,
            applied: BTreeSet::new(),
            shown: Vec::new(),
            local: HashMap::new(),
            replay: HashMap::new(),
        }
    }
}

impl SurfaceStore {
    /// For a session whose surfaces are yet to be replayed, with what was
    /// entered on them before.
    pub(super) fn with_unsent(inputs: BTreeMap<InputPlace, SurfaceInput>) -> Self {
        Self {
            unsent: Unsent::saved(inputs),
            replaying: true,
            ..Self::default()
        }
    }

    pub(super) fn begin_replay(&mut self) {
        let mut previous = std::mem::take(self);
        self.unsent = std::mem::take(&mut previous.unsent);
        self.replaying = true;
        self.replay = previous
            .local
            .drain()
            .filter_map(|(id, mut state)| {
                // Its fields start over, though what was entered goes back.
                state.touched.clear();
                if state.sections.is_empty()
                    && state.answers.is_empty()
                    && state.searches.is_empty()
                {
                    return None;
                }
                let snapshot = Snapshot::read(&previous.processor, &id);
                Some((id, (state, snapshot)))
            })
            .collect();
    }

    pub(super) fn finish_replay(&mut self) -> bool {
        self.replaying = false;
        self.row_texts.get_mut().clear();
        let mut restored = false;
        // First, so that a list the user entered something in is the same one.
        for surface in self.unsent.surfaces() {
            if self.processor.surface(&surface).is_none() {
                continue;
            }
            self.unsent.forget_rewritten(&surface, &self.agent);
            restored |= self.unsent.put_back(&surface, &mut self.processor);
            self.unsent.forget_unshown(&surface, &self.processor);
        }
        for (id, (mut state, before)) in self.replay.drain() {
            if let Some(local) = self.local.get_mut(&id) {
                if let Some(after) = Snapshot::read(&self.processor, &id) {
                    after.reconcile(before, &mut state);
                }
                *local = state;
                restored = true;
            }
        }
        restored
    }

    /// The daemon makes the first call for each surface on a page whole.
    /// Keep later changes on that page, but never undo even a deletion in
    /// the newer suffix. Leave that suffix last in keyboard order.
    pub(super) fn prepend<'a>(
        &mut self,
        calls: impl Iterator<Item = (&'a ToolCallId, &'a str, &'a [Value])>,
    ) -> BTreeSet<ToolCallId> {
        let newer = self.shown.len();
        let mut applied = BTreeSet::new();
        for (call, surface, messages) in calls {
            if !self.shown[..newer].iter().any(|(id, _)| id == surface)
                && self.apply(call, surface, messages)
            {
                applied.insert(call.clone());
            }
        }
        self.shown.rotate_left(newer);
        applied
    }

    /// Applies the `messages` call `call` carries about `surface`, unless
    /// it has them already, and says whether it applied them.
    pub(super) fn apply(&mut self, call: &ToolCallId, surface: &str, messages: &[Value]) -> bool {
        if !self.applied.insert(call.clone()) {
            return false;
        }
        let before = self
            .local
            .get(surface)
            .filter(|local| {
                !local.answers.is_empty()
                    || !local.carried.is_empty()
                    || local.sections.keys().any(|t| t.scope.index().is_some())
                    || local.selections.keys().any(|t| t.scope.index().is_some())
                    || local.searches.keys().any(|t| t.scope.index().is_some())
                    || local.touched.keys().any(|t| t.scope.index().is_some())
            })
            .and_then(|_| Snapshot::read(&self.processor, surface));
        let messages = Value::Array(messages.to_vec());
        self.row_texts.get_mut().clear();
        let _ = self.agent.process(&messages);
        let processed = self.processor.process(&messages);
        for error in processed.errors() {
            tracing::debug!(target: "rho_coding_agent::tui::surface::store", surface, error = error.message(), "a2ui message refused");
        }
        if processed
            .changes
            .iter()
            .any(|change| matches!(change, Change::SurfaceCreated { .. }))
        {
            self.unsent.made(surface, call);
        }
        // Reconcile only after the complete call, including delete + create.
        if self.processor.surface(surface).is_none() {
            self.local.remove(surface);
        } else {
            let local = self.local.entry(surface.to_owned()).or_default();
            if let Some(after) = Snapshot::read(&self.processor, surface) {
                after.reconcile(before, local);
            }
        }
        if !self.replaying {
            self.unsent.forget_rewritten(surface, &self.agent);
            self.forget_unsent_gone(surface);
        }
        self.shown.retain(|(shown, _)| shown != surface);
        self.shown.push((surface.to_owned(), call.clone()));
        true
    }

    /// Drops what was entered on `surface` and is not on it any more.
    fn forget_unsent_gone(&mut self, surface: &str) {
        self.unsent.forget_overwritten(surface, &self.processor);
        self.unsent.forget_unshown(surface, &self.processor);
    }

    /// Whether a surface was found too large to keep what is entered on it,
    /// since the last call.
    pub(super) fn take_too_large(&mut self) -> Option<TooLarge> {
        self.unsent.take_too_large()
    }

    /// The session took `sent`, the event `action` of `button`.
    pub(super) fn sent(
        &mut self,
        surface: &str,
        button: &Target,
        action: &Action,
        sent: &Dispatched,
    ) {
        let whole_model = sent.data_model.is_some();
        self.unsent.forget(surface, |path, _| {
            whole_model || reconcile::carries(action, &button.scope, path)
        });
    }

    /// Keeps nothing of what was entered any more; the surfaces still have
    /// it. Returns the change to save.
    pub(super) fn forget_unsent(&mut self) -> InputChanges {
        for surface in self.unsent.surfaces() {
            self.unsent.forget(&surface, |_, _| true);
        }
        self.unsent.take_changes()
    }

    /// What was entered, sent or dropped since the last call. Nothing amid a
    /// replay, whose end may drop it, as it does a password.
    pub(super) fn take_input_changes(&mut self) -> InputChanges {
        if self.replaying {
            return InputChanges::new();
        }
        self.unsent.take_changes()
    }

    /// The data that `control` of `surface` stands for.
    pub(super) fn stands_for(&self, surface: &str, control: &tree::Focusable) -> StandsFor {
        let Some(surface) = self.processor.surface(surface) else {
            return StandsFor::default();
        };
        let scope = &control.target.scope;
        let context = match &control.control {
            tree::Control::Button(tree::Button::Ready { action, .. }) => {
                reconcile::payload(surface, scope, action)
            }
            _ => None,
        };
        StandsFor {
            list: reconcile::template_list(surface, scope).map(|(_, list)| list.clone()),
            context,
        }
    }

    pub(super) fn open_section(&mut self, surface: &str, target: &Target, open: bool) {
        if let Some(local) = self.local.get_mut(surface) {
            local.sections.insert(target.clone(), open);
        }
    }

    pub(super) fn clear_answers(&mut self) -> bool {
        let mut changed = false;
        for local in self.local.values_mut() {
            changed |= !local.answers.is_empty() || !local.carried.is_empty();
            local.answers.clear();
            local.carried.clear();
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

    /// Locks the controls beside a title whose values the event of `action`
    /// just brought to the session, as a button's answer locks its group. A
    /// whole data model sent along locks none: it goes with every event, also
    /// one that answers nothing.
    pub(super) fn lock_carried(&mut self, surface: &str, scope: &Scope, action: &Action) {
        let Some(shown) = Snapshot::read(&self.processor, surface) else {
            return;
        };
        let carried = shown.carried(&self.processor, surface, scope, action);
        let local = self.local.entry(surface.to_owned()).or_default();
        local.carried.extend(carried);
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
        let Some(shown) = self.processor.surface_mut(surface) else {
            return;
        };
        let previous = shown.data().get(binding);
        let list_changed =
            (value.is_array() || previous.is_some_and(Value::is_array)) && previous != Some(&value);
        if let Err(error) = shown.set_data(binding, value.clone()) {
            tracing::debug!(target: "rho_coding_agent::tui::surface::store", %error, "a surface's data model refused a write");
            return;
        }
        self.row_texts.get_mut().clear();
        if list_changed {
            if let Some(local) = self.local.get_mut(surface) {
                local.forget_list(&binding.to_string());
            }
        }
        if let Some(agent) = self.agent.surface(surface) {
            self.unsent.enter(surface, binding, value, agent.data());
            if self.replaying {
                self.unsent
                    .forget_password(surface, binding, &self.processor);
            } else {
                self.forget_unsent_gone(surface);
            }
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

    /// The control at `index` of the keyboard's stops on `surface`.
    pub(super) fn stop(&self, surface: &str, index: usize) -> Option<tree::Focusable> {
        self.tree(surface)?.focusables.into_iter().nth(index)
    }

    /// Remembers that the user edited or left `stop`, if it is a field.
    pub(super) fn touch(&mut self, surface: &str, stop: tree::Focusable) {
        let tree::Control::Field { binding, .. } = stop.control else {
            return;
        };
        self.local
            .entry(surface.to_owned())
            .or_default()
            .touched
            .insert(stop.target, binding);
    }

    /// Runs `action` of `target`, which the user just activated.
    pub(super) fn dispatch(
        &mut self,
        surface: &str,
        target: &Target,
        action: &Action,
    ) -> Option<Dispatched> {
        self.row_texts.get_mut().clear();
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

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
